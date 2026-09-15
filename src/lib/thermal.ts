import type { GPUInfo, TuningResult } from "./types";

export function parseThreshold(value: string | number): number | null {
  if (typeof value === "string" && value.trim() === "") return null;
  const parsed = Number(value);
  return Number.isInteger(parsed) && parsed >= 60 && parsed <= 95 ? parsed : null;
}

interface MonitorOptions {
  targets: () => GPUInfo[];
  threshold: () => number;
  temperature: (uuid: string) => Promise<number>;
  reset: (index: number, uuid: string) => Promise<TuningResult>;
  notify: (success: boolean, message: string) => void;
  warnings: () => Promise<string[]>;
  schedule: (callback: () => void, delay: number) => ReturnType<typeof setTimeout>;
  cancel: (timer: ReturnType<typeof setTimeout>) => void;
  now?: () => number;
}

// One bounded in-flight operation per GPU. A hung call remains isolated until it settles.
export function startThermalMonitor(options: MonitorOptions): () => void {
  let active = true;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const pending = new Map<string, { since: number; timedOut: boolean }>();
  const retryAfter = new Map<string, number>();
  const errorAfter = new Map<string, number>();
  const now = options.now ?? Date.now;
  let warningsPending = false;
  const report = (uuid: string, message: string) => {
    if (active && now() >= (errorAfter.get(uuid) ?? 0)) {
      errorAfter.set(uuid, now() + 30000);
      options.notify(false, message);
    }
  };
  const check = async (gpu: GPUInfo, request: { since: number; timedOut: boolean }) => {
    try {
      const temperature = await options.temperature(gpu.uuid);
      if (!active || request.timedOut) return;
      const threshold = parseThreshold(options.threshold());
      if (threshold === null) throw new Error("Temperature threshold must be an integer from 60 to 95 C.");
      if (temperature >= threshold && now() >= (retryAfter.get(gpu.uuid) ?? 0)) {
        retryAfter.set(gpu.uuid, now() + 5000);
        const result = await options.reset(gpu.index, gpu.uuid);
        retryAfter.set(gpu.uuid, now() + (result.success ? 30000 : 5000));
        if (active) options.notify(result.success, 'GPU ' + gpu.index + ': ' + result.messages.join('; '));
      }
    } catch (error) {
      report(gpu.uuid, 'GPU ' + gpu.index + ' thermal protection: ' + String(error));
    } finally {
      pending.delete(gpu.uuid);
    }
  };
  const tick = () => {
    if (!active) return;
    for (const gpu of options.targets()) {
      const request = pending.get(gpu.uuid);
      if (request) {
        if (!request.timedOut && now() - request.since >= 5000) {
          request.timedOut = true;
          report(gpu.uuid, 'GPU ' + gpu.index + ': thermal operation timed out; this GPU is isolated until the driver responds.');
        }
        continue;
      }
      const next = { since: now(), timedOut: false };
      pending.set(gpu.uuid, next);
      void check(gpu, next);
    }
    if (!warningsPending) {
      warningsPending = true;
      void options.warnings().then(warnings => {
        if (active && warnings.length) options.notify(false, 'Logging warning: ' + warnings.join('; '));
      }).catch(error => report('logs', 'Log warning check failed: ' + String(error)))
        .finally(() => { warningsPending = false; });
    }
    timer = options.schedule(tick, 1000);
  };
  tick();
  return () => {
    active = false;
    if (timer !== undefined) options.cancel(timer);
  };
}
