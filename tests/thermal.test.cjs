const { test } = require('node:test');
const assert = require('node:assert/strict');
const { parseThreshold, startThermalMonitor } = require('./load.cjs')('src/lib/thermal.ts');
const flush = () => new Promise(resolve => setImmediate(resolve));

function monitor(overrides = {}) {
  const tasks = []; const writes = []; const notices = [];
  const result = { success: true, messages: ['restored'] };
  let time = 100000;
  let targets = [{ index: 0, uuid: 'gpu-a' }, { index: 1, uuid: 'gpu-b' }];
  let threshold = 85;
  const stop = startThermalMonitor({
    targets: () => targets, threshold: () => threshold,
    temperature: async () => 90,
    reset: async (index, uuid) => { writes.push([index, uuid]); return result; },
    warnings: async () => [],
    notify: (success, message) => notices.push([success, message]),
    schedule: callback => { tasks.push(callback); return callback; },
    cancel: callback => { const index = tasks.indexOf(callback); if (index >= 0) tasks.splice(index, 1); },
    now: () => time,
    ...overrides
  });
  return { stop, tasks, writes, notices, advance: n => time += n, setThreshold: n => threshold = n, setTargets: t => targets = t };
}

test('temperature threshold rejects empty, fractional and out-of-range values', () => {
  for (const value of ['', ' ', '-', 0, 59, 96, 1000, NaN, Infinity, 85.5]) assert.equal(parseThreshold(value), null);
  for (const value of [60, 85, 95]) assert.equal(parseThreshold(String(value)), value);
});
test('all GPU identities remain monitored with independent cooldowns', async () => {
  const m = monitor(); await flush();
  assert.deepEqual(m.writes, [[0, 'gpu-a'], [1, 'gpu-b']]);
  assert.equal(m.tasks.length, 1);
  m.setTargets([{ index: 4, uuid: 'gpu-a' }, { index: 1, uuid: 'gpu-b' }]);
  m.tasks.shift()(); await flush(); assert.equal(m.writes.length, 2);
  m.advance(30001); m.tasks.shift()(); await flush();
  assert.deepEqual(m.writes[2], [4, 'gpu-a']);
  m.stop(); assert.equal(m.tasks.length, 0);
});
test('slow reads never overlap and cleanup prevents a late reset', async () => {
  let resolve;
  const m = monitor({ temperature: () => new Promise(r => resolve = r) });
  assert.equal(m.tasks.length, 1);
  m.stop(); resolve(95); await flush();
  assert.equal(m.writes.length, 0); assert.equal(m.tasks.length, 0);
});
test('failed resets retry after five seconds and retain failure notification', async () => {
  let writes = 0;
  const m = monitor({ reset: async () => { writes++; return { success: false, messages: ['core failed'] }; } });
  await flush(); assert.equal(writes, 2); assert.equal(m.notices[0][0], false);
  m.advance(4000); m.tasks.shift()(); await flush(); assert.equal(writes, 2);
  m.advance(1001); m.tasks.shift()(); await flush(); assert.equal(writes, 4);
  m.stop();
});
test('read failure on one GPU preserves protection of the other', async () => {
  const m = monitor({ temperature: async uuid => { if (uuid === 'gpu-a') throw Error('driver unavailable'); return 90; } });
  await flush(); assert.deepEqual(m.writes, [[1, 'gpu-b']]);
  assert.match(m.notices[0][1], /driver unavailable/); m.stop();
});
test('threshold changes are consumed without restarting the monitor', async () => {
  const m = monitor(); await flush();
  m.advance(30001); m.setThreshold(95); m.tasks.shift()(); await flush();
  assert.equal(m.writes.length, 2); m.stop();
});

test('hung GPU read is isolated, times out once, and healthy GPU keeps running', async () => {
  let resolveA; let readsA = 0;
  const m = monitor({ temperature: uuid => { if (uuid === 'gpu-a') { readsA++; return new Promise(r => resolveA = r); } return Promise.resolve(90); } });
  await flush(); assert.deepEqual(m.writes, [[1, 'gpu-b']]);
  m.advance(6000); m.tasks.shift()(); await flush();
  assert.ok(m.notices.some(n => /timed out/.test(n[1])));
  m.advance(30001); m.tasks.shift()(); await flush();
  assert.equal(readsA, 1); assert.equal(m.writes.length, 2);
  resolveA(99); await flush();
  assert.ok(m.writes.every(w => w[1] === 'gpu-b')); // stale sample cannot reset A
  m.stop();
});

test('hung reset on one GPU and hung warning poll cannot stall healthy GPUs', async () => {
  const writes = []; let warningCalls = 0;
  const m = monitor({
    reset: (index, uuid) => { writes.push(uuid); return uuid === 'gpu-a' ? new Promise(() => {}) : Promise.resolve({success:true,messages:[]}); },
    warnings: () => { warningCalls++; return new Promise(() => {}); }
  });
  await flush(); m.advance(30001); m.tasks.shift()(); await flush();
  assert.deepEqual(writes, ['gpu-a','gpu-b','gpu-b']);
  assert.equal(warningCalls, 1); m.stop();
});
