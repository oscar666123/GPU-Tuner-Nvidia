import { useEffect, useState } from "react";
import { parseThreshold } from "../lib/thermal";
import { api } from "../lib/api";
import type { ToastState } from "../components/Toast";

interface SafetyProps {
  gpuIndex: number;
  gpuUuid: string | undefined;
  threshold: number;
  onThresholdChange: (value: number) => void;
  onNotify: (toast: ToastState) => void;
}

export default function Safety({ gpuIndex, gpuUuid, threshold, onThresholdChange, onNotify }: SafetyProps) {
  const [draft, setDraft] = useState(String(threshold));
  useEffect(() => setDraft(String(threshold)), [threshold]);
  const commitThreshold = () => {
    const next = parseThreshold(draft);
    if (next === null) {
      setDraft(String(threshold));
      onNotify({ tone: "error", message: "Enter a whole temperature from 60 to 95 C." });
    } else {
      onThresholdChange(next);
      setDraft(String(next));
    }
  };
  const [checking, setChecking] = useState(false);

  const checkNow = async () => {
    if (!gpuUuid) return;
    setChecking(true);
    try {
      const temperature = await api.getTemperature(gpuUuid);
      if (temperature >= threshold) {
        const result = await api.protectGpu(gpuIndex, gpuUuid);
        onNotify({ tone: result.success ? "success" : "error", message: result.messages.join("; ") });
        return;
      }
      onNotify({ tone: "success", message: `Temperature ${temperature} C is below threshold` });
    } catch (err) {
      onNotify({ tone: "error", message: String(err) });
    } finally {
      setChecking(false);
    }
  };

  return (
    <div className="page">
      <header className="page-header">
        <div>
          <p className="eyebrow">Thermal Protection</p>
          <h2>Safety</h2>
        </div>
      </header>

      <section className="panel">
        <div className="range-row">
          <div>
            <label>Temperature Protection Threshold</label>
            <span>Default 85 C</span>
          </div>
          <input
            type="range"
            min={60}
            max={95}
            step={1}
            value={threshold}
            onChange={(event) => onThresholdChange(Number(event.target.value))}
          />
          <div className="number-input">
            <input
              type="number"
              min={60}
              max={95}
              value={draft}
              onChange={(event) => setDraft(event.target.value)}
              onBlur={commitThreshold}
              onKeyDown={(event) => { if (event.key === "Enter") event.currentTarget.blur(); }}
            />
            <span>C</span>
          </div>
        </div>
        <div className="banner">
          While this application is open, all detected GPUs are checked across every page. Each GPU is checked independently every second. A GPU reaching the threshold triggers clock recovery while preserving its power limit. Timed-out GPUs are isolated until the driver responds.
        </div>
        <div className="actions">
          <button className="button primary" type="button" onClick={checkNow} disabled={checking || !gpuUuid}>
            {checking ? "Checking..." : "Check Now"}
          </button>
        </div>
      </section>

      <section className="panel safety-guidance">
        <div>
          <h3>Administrator Access</h3>
          <p>Administrator privileges authorize tuning and reset commands sent to the NVIDIA driver. Monitoring remains read-only.</p>
        </div>
        <div>
          <h3>Driver Write Scope</h3>
          <ul>
            <li>Apply writes only the checked Power Limit, Core Clock, Memory Clock, Core Offset, and Memory Offset settings.</li>
            <li>Restore All Defaults resets the power limit, locked clocks, and clock offsets for the selected GPU.</li>
            <li>Unsupported values can be rejected or rounded to a frequency step supported by the GPU and driver.</li>
          </ul>
        </div>
        <div>
          <h3>Risk and Recovery</h3>
          <p>Tuning can cause instability, driver resets, application crashes, or a temporary black screen. Apply small changes, verify stability, and use Restore All Defaults after unstable behavior.</p>
        </div>
      </section>
    </div>
  );
}
