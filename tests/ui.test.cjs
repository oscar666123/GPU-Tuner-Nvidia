const { test } = require('node:test');
const assert = require('node:assert/strict');
const React = require('react');
const Renderer = require('react-test-renderer');
const { act } = Renderer;
const load = require('./load.cjs');
const gpus = [{ index: 0, uuid: 'gpu-a', name: 'GPU A' }, { index: 1, uuid: 'gpu-b', name: 'GPU B' }];
const caps = { can_set_power_limit: 'supported', can_set_core_clock: 'supported', can_set_memory_clock: 'supported', can_set_core_clock_offset: 'supported', can_set_memory_clock_offset: 'supported', power_limit_min_watts: 100, power_limit_max_watts: 300, core_clock_min_mhz: 100, core_clock_max_mhz: 2000, memory_clock_min_mhz: 100, memory_clock_max_mhz: 5000, core_clock_offset_min_mhz: -200, core_clock_offset_max_mhz: 300, memory_clock_offset_min_mhz: -500, memory_clock_offset_max_mhz: 1500, notes: [] };
const telemetry = { power_limit_watts: 200, core_clock_mhz: 1000, memory_clock_mhz: 2000 };
const button = (view, text) => view.root.findAllByType('button').find(b => b.children.join('') === text);
const dialogMock = props => React.createElement('test-dialog', props);

test('GPU query failure clears selection and blocks applying stale values', async () => {
  const writes = []; const notices = [];
  const api = { getCapabilities: async index => { if (index === 1) throw Error('GPU B read failed'); return caps; }, getTelemetry: async () => telemetry, applyTuning: async c => { writes.push(c); return { success: true, messages: [] }; } };
  const Tuning = load('src/pages/Tuning.tsx', { '../lib/api': { api }, '../components/ConfirmDialog': { default: dialogMock, __esModule: true } }).default;
  const props = { gpuIndex: 0, gpus, onGpuChange() {}, onNotify: notice => notices.push(notice) };
  let view;
  await act(async () => { view = Renderer.create(React.createElement(Tuning, props)); });
  assert.equal(button(view, 'Apply').props.disabled, false);
  await act(async () => view.root.findAllByType('input').find(x => x.props.type === 'checkbox').props.onChange({ target: { checked: true } }));
  await act(async () => view.update(React.createElement(Tuning, { ...props, gpuIndex: 1 })));
  assert.equal(button(view, 'Apply').props.disabled, true);
  assert.ok(view.root.findAllByType('input').filter(x => x.props.type === 'checkbox').every(x => !x.props.checked));
  await act(async () => view.root.findAllByType('test-dialog')[0].props.onConfirm());
  assert.equal(writes.length, 0); assert.match(notices[0].message, /GPU B read failed/);
  view.unmount();
});

test('late response from the previous GPU cannot unlock the current GPU', async () => {
  let resolveA;
  const api = { getCapabilities: index => index === 0 ? new Promise(resolve => resolveA = resolve) : Promise.reject(Error('read failed')), getTelemetry: async () => telemetry };
  const Tuning = load('src/pages/Tuning.tsx', { '../lib/api': { api } }).default;
  const props = { gpuIndex: 0, gpus, onGpuChange() {}, onNotify() {} };
  let view;
  await act(async () => { view = Renderer.create(React.createElement(Tuning, props)); });
  await act(async () => view.update(React.createElement(Tuning, { ...props, gpuIndex: 1 })));
  await act(async () => resolveA(caps));
  assert.equal(button(view, 'Apply').props.disabled, true); view.unmount();
});

test('old profile requires explicit save with the selected UUID before applying', async () => {
  const saved = []; const writes = [];
  const old = { name: 'legacy', gpu_index: 0, gpu_uuid: null, power_limit_watts: 200, core_clock_mhz: null, memory_clock_mhz: null, core_clock_offset_mhz: 0, memory_clock_offset_mhz: 0 };
  const api = { listProfiles: async () => [old], saveProfile: async p => saved.push(p), applyTuning: async c => writes.push(c) };
  const Profiles = load('src/pages/Profiles.tsx', { '../lib/api': { api }, '../components/ConfirmDialog': { default: dialogMock, __esModule: true } }).default;
  let view;
  await act(async () => { view = Renderer.create(React.createElement(Profiles, { gpuIndex: 1, gpus, onGpuChange() {}, onNotify() {} })); });
  await act(async () => button(view, 'Load').props.onClick());
  assert.equal(view.root.findByType('test-dialog').props.open, false);
  assert.equal(writes.length, 0);
  await act(async () => button(view, 'Save Profile').props.onClick());
  assert.equal(saved[0].gpu_uuid, 'gpu-b'); assert.equal(saved[0].power_limit_watts, 200);
  view.unmount();
});

test('invalid temperature draft preserves the last committed threshold', async () => {
  const values = [];
  const Safety = load('src/pages/Safety.tsx', { '../lib/api': { api: {} } }).default;
  let view;
  await act(async () => { view = Renderer.create(React.createElement(Safety, { gpuIndex: 0, gpuUuid: 'gpu-a', threshold: 85, onThresholdChange: n => values.push(n), onNotify() {} })); });
  const input = () => view.root.findAllByType('input').find(x => x.props.type === 'number');
  for (const text of ['', '1000', '85.5']) {
    await act(async () => input().props.onChange({ target: { value: text } }));
    await act(async () => input().props.onBlur());
    assert.equal(input().props.value, '85');
  }
  assert.deepEqual(values, []);
  await act(async () => input().props.onChange({ target: { value: '95' } }));
  await act(async () => input().props.onBlur());
  assert.deepEqual(values, [95]); view.unmount();
});

test('App wires selected GPU into Safety and Check Now uses thermal recovery', async () => {
  const calls = [];
  const api = {
    getGpuList: async () => gpus,
    getTemperature: async uuid => { calls.push(['read',uuid]); return 90; },
    protectGpu: async (index, uuid) => { calls.push(['protect',index,uuid]); return {success:true,messages:['preserved power']}; },
    resetGpuSettings: async () => { throw Error('Full default restore used during thermal protection'); }
  };
  const stub = tag => ({__esModule:true,default:p=>React.createElement(tag,p,p.children)});
  const App = load('src/App.tsx', {
    './lib/api': {api}, '../lib/api': {api},
    './lib/thermal': {parseThreshold:Number,startThermalMonitor:()=>()=>{}},
    './components/Layout': stub('layout'), './components/Toast': stub('toast'), './pages/Dashboard': stub('dashboard')
  }).default;
  let view;
  await act(async()=> {view=Renderer.create(React.createElement(App));});
  await act(async()=>view.root.findByType('dashboard').props.onGpuChange(1));
  await act(async()=>view.root.findByType('layout').props.onNavigate('safety'));
  assert.equal(button(view,'Check Now').props.disabled,false);
  await act(async()=>button(view,'Check Now').props.onClick());
  assert.deepEqual(calls,[['read','gpu-b'],['protect',1,'gpu-b']]);
  view.unmount();
});
