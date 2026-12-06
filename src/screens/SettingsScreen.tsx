import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { reloadLocalMaxcore } from "../memory/local-maxcore";

import { McpSection } from "../mcp/McpSection";
import { ServersSection } from "../servers/ServersSection";
import { ReparseSection } from "../jobs/ReparseSection";
import type { CpuPresetInfo, KeySource, ModelInfo } from "../types";

/** Seed/fallback default — the review-conditioned value (ADR-015 amendment); the live list drives options. */
const DEFAULT_MODEL = "claude-sonnet-4-6";

export function SettingsScreen() {
  const [orcaPath, setOrcaPath] = useState("");
  const [savedPath, setSavedPath] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // --- xtb (standalone pre-optimizer, 2.5.5) ---
  const [xtbPath, setXtbPath] = useState("");
  const [savedXtbPath, setSavedXtbPath] = useState("");
  const [savingXtb, setSavingXtb] = useState(false);
  const [xtbVersion, setXtbVersion] = useState<string | null>(null);
  const [checkingXtb, setCheckingXtb] = useState(false);

  // --- CPU pinning (domain rule #8) ---
  const [presets, setPresets] = useState<CpuPresetInfo[]>([]);
  const [cpuPreset, setCpuPreset] = useState("interactive");
  const [cpuMask, setCpuMask] = useState("8-15");
  const [cpuNprocs, setCpuNprocs] = useState("8");
  const [cpuSaved, setCpuSaved] = useState(false);

  // --- Anthropic API key (ADR-015). The key never enters the webview: we hold
  // only the input value (cleared right after Save) and the source STATE. ---
  const [apiKeyInput, setApiKeyInput] = useState("");
  const [keySource, setKeySource] = useState<KeySource | null>(null);
  const [savingKey, setSavingKey] = useState(false);
  const [checkingKey, setCheckingKey] = useState(false);
  const [keyCheck, setKeyCheck] = useState<string | null>(null);

  // --- Explain model (ADR-015): options from the LIVE /v1/models, stored in settings. ---
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [selectedModel, setSelectedModel] = useState(DEFAULT_MODEL);
  const [loadingModels, setLoadingModels] = useState(false);
  const [modelsError, setModelsError] = useState<string | null>(null);

  const loadSettings = useCallback(async () => {
    try {
      const [settings, presetList] = await Promise.all([
        invoke<Record<string, string>>("get_settings"),
        invoke<CpuPresetInfo[]>("get_cpu_presets"),
      ]);
      const path = settings.orca_path ?? "";
      setOrcaPath(path);
      setSavedPath(path);
      const xtb = settings.xtb_path ?? "";
      setXtbPath(xtb);
      setSavedXtbPath(xtb);
      setPresets(presetList);
      setCpuPreset(settings.cpu_preset ?? "interactive");
      setCpuMask(settings.cpu_mask ?? "8-15");
      setCpuNprocs(settings.cpu_nprocs ?? "8");
      setSelectedModel(settings.anthropic_model ?? DEFAULT_MODEL);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  const loadKeySource = useCallback(async () => {
    try {
      setKeySource(await invoke<KeySource>("api_key_status"));
    } catch (e) {
      setError(String(e));
    }
  }, []);

  const loadModels = useCallback(async () => {
    setLoadingModels(true);
    setModelsError(null);
    try {
      setModels(await invoke<ModelInfo[]>("list_anthropic_models"));
    } catch (e) {
      setModelsError(String(e));
      setModels([]);
    } finally {
      setLoadingModels(false);
    }
  }, []);

  useEffect(() => {
    loadSettings();
    loadKeySource();
  }, [loadSettings, loadKeySource]);

  // Load the live model list only when a usable key exists (so a key-less start isn't an error).
  useEffect(() => {
    const s = keySource?.state;
    if (s === "stored-in-keyring" || s === "from-environment") loadModels();
    else setModels([]);
  }, [keySource, loadModels]);

  const changeModel = async (id: string) => {
    setSelectedModel(id);
    try {
      await invoke("set_setting", { key: "anthropic_model", value: id });
    } catch (e) {
      setError(String(e));
    }
  };

  const saveOrcaPath = async () => {
    setSaving(true);
    setError(null);
    try {
      await invoke("set_setting", { key: "orca_path", value: orcaPath });
      setSavedPath(orcaPath);
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  };

  const saveCpu = async () => {
    setError(null);
    setCpuSaved(false);
    try {
      await invoke("set_setting", { key: "cpu_preset", value: cpuPreset });
      if (cpuPreset === "custom") {
        await invoke("set_setting", { key: "cpu_mask", value: cpuMask });
        await invoke("set_setting", { key: "cpu_nprocs", value: cpuNprocs });
      }
      // The local default %maxcore depends on the preset's ranks (ADR-024 o26.13.4): re-read it.
      void reloadLocalMaxcore();
      setCpuSaved(true);
    } catch (e) {
      setError(String(e));
    }
  };

  const saveXtbPath = async () => {
    setSavingXtb(true);
    setError(null);
    try {
      await invoke("set_setting", { key: "xtb_path", value: xtbPath });
      setSavedXtbPath(xtbPath);
    } catch (e) {
      setError(String(e));
    } finally {
      setSavingXtb(false);
    }
  };

  const checkXtb = async () => {
    setCheckingXtb(true);
    setXtbVersion(null);
    setError(null);
    try {
      // Verifies the saved path (persist first so the command reads what's shown).
      if (xtbPath !== savedXtbPath) await saveXtbPath();
      setXtbVersion(await invoke<string>("xtb_version"));
    } catch (e) {
      setError(String(e));
    } finally {
      setCheckingXtb(false);
    }
  };

  const saveApiKey = async () => {
    setSavingKey(true);
    setError(null);
    setKeyCheck(null);
    try {
      await invoke("set_api_key", { key: apiKeyInput });
      // Don't hold the secret in state longer than needed (ADR-015).
      setApiKeyInput("");
      await loadKeySource();
    } catch (e) {
      setError(String(e));
    } finally {
      setSavingKey(false);
    }
  };

  const deleteApiKey = async () => {
    setError(null);
    setKeyCheck(null);
    try {
      await invoke("delete_api_key");
      await loadKeySource();
    } catch (e) {
      setError(String(e));
    }
  };

  const checkApiKey = async () => {
    setCheckingKey(true);
    setKeyCheck(null);
    setError(null);
    try {
      setKeyCheck(await invoke<string>("verify_api_key"));
    } catch (e) {
      setError(String(e));
    } finally {
      setCheckingKey(false);
    }
  };

  const dirty = orcaPath !== savedPath;
  const xtbDirty = xtbPath !== savedXtbPath;
  const isCustom = cpuPreset === "custom";
  // "Check" only makes sense when a usable key exists — a network call in the
  // absent/unavailable states would report a misleading "could not reach
  // Anthropic" when the real problem is that there is no key to check (ADR-015).
  const keyState = keySource?.state;
  const canCheckKey = keyState === "stored-in-keyring" || keyState === "from-environment";
  // TASK 2: say it in Settings immediately when the key can't reach the saved model — not as a
  // surprise on the first Explain. Only meaningful once the live list has loaded.
  const selectedUnavailable = models.length > 0 && !models.some((m) => m.id === selectedModel);

  return (
    <div className="screen">
      <h2 className="section-title">Settings</h2>

      {/* Two independent stacks (app.css `.settings-columns`): everything but MCP on the left, the tall
          MCP card on the right; one column below 1100 px. The left stack's cards are not re-indented. */}
      <div className="settings-columns">
      <div className="settings-col">
      <div className="card">
        <div className="field">
          <label className="label" htmlFor="orca-path">
            ORCA executable path
          </label>
          <div className="row">
            <input
              id="orca-path"
              className="input mono"
              style={{ flex: 1 }}
              value={orcaPath}
              onChange={(e) => setOrcaPath(e.currentTarget.value)}
              spellCheck={false}
            />
            <button
              className="btn btn-primary"
              onClick={saveOrcaPath}
              disabled={!dirty || saving}
            >
              {saving ? "Saving…" : "Save"}
            </button>
          </div>
          <div style={{ fontSize: 12, marginTop: 2 }}>
            {dirty ? (
              <span style={{ color: "var(--warn)" }}>Unsaved change</span>
            ) : (
              <span style={{ color: "var(--ok)" }}>Configured</span>
            )}
          </div>
        </div>
      </div>

      <div className="card" style={{ marginTop: 12 }}>
        <div className="field">
          <label className="label" htmlFor="xtb-path">
            xtb executable path
          </label>
          <div style={{ fontSize: 12, color: "var(--muted)", marginBottom: 6 }}>
            Standalone <span className="mono">xtb</span> for pre-optimization (not
            xtb-via-ORCA). Point this at the binary — an absolute path is best.
          </div>
          <div className="row">
            <input
              id="xtb-path"
              className="input mono"
              style={{ flex: 1 }}
              value={xtbPath}
              onChange={(e) => setXtbPath(e.currentTarget.value)}
              spellCheck={false}
            />
            <button
              className="btn btn-primary"
              onClick={saveXtbPath}
              disabled={!xtbDirty || savingXtb}
            >
              {savingXtb ? "Saving…" : "Save"}
            </button>
            <button className="btn" onClick={checkXtb} disabled={checkingXtb}>
              {checkingXtb ? "Checking…" : "Check"}
            </button>
          </div>
          <div style={{ fontSize: 12, marginTop: 2 }}>
            {xtbVersion ? (
              <span style={{ color: "var(--ok)" }}>{xtbVersion}</span>
            ) : xtbDirty ? (
              <span style={{ color: "var(--warn)" }}>Unsaved change</span>
            ) : (
              <span style={{ color: "var(--muted)" }}>
                Configured — click Check to verify.
              </span>
            )}
          </div>
        </div>
      </div>

      <div className="card" style={{ marginTop: 12 }}>
        <div className="field">
          <label className="label">CPU cores for ORCA</label>
          <div style={{ fontSize: 12, color: "var(--muted)", marginBottom: 8 }}>
            ORCA is pinned to these cores with <span className="mono">taskset</span>;{" "}
            <span className="mono">%pal nprocs</span> is aligned to the rank count
            automatically. Measured on this machine — see the performance notes.
          </div>

          {presets.map((p) => (
            <label
              key={p.id}
              className="radio-row"
              style={{ display: "flex", gap: 8, alignItems: "flex-start", marginBottom: 8 }}
            >
              <input
                type="radio"
                name="cpu-preset"
                checked={cpuPreset === p.id}
                onChange={() => setCpuPreset(p.id)}
              />
              <span>
                <span style={{ fontWeight: 500 }}>{p.label}</span>{" "}
                <span className="mono" style={{ color: "var(--muted)", fontSize: 12 }}>
                  ({p.mask}, {p.nprocs} ranks)
                </span>
                <div style={{ fontSize: 12, color: "var(--muted)" }}>{p.description}</div>
              </span>
            </label>
          ))}

          <label
            className="radio-row"
            style={{ display: "flex", gap: 8, alignItems: "flex-start", marginBottom: 8 }}
          >
            <input
              type="radio"
              name="cpu-preset"
              checked={isCustom}
              onChange={() => setCpuPreset("custom")}
            />
            <span style={{ flex: 1 }}>
              <span style={{ fontWeight: 500 }}>Custom</span>
              <div style={{ fontSize: 12, color: "var(--muted)", marginBottom: 6 }}>
                For a different machine. Masks are machine-specific — check{" "}
                <span className="mono">lscpu -e</span> for your topology.
              </div>
              <div className="row">
                <div className="field" style={{ margin: 0 }}>
                  <label className="label" htmlFor="cpu-mask">
                    taskset mask
                  </label>
                  <input
                    id="cpu-mask"
                    className="input mono"
                    style={{ width: 160 }}
                    value={cpuMask}
                    disabled={!isCustom}
                    onChange={(e) => setCpuMask(e.currentTarget.value)}
                    spellCheck={false}
                  />
                </div>
                <div className="field" style={{ margin: 0 }}>
                  <label className="label" htmlFor="cpu-nprocs">
                    nprocs
                  </label>
                  <input
                    id="cpu-nprocs"
                    className="input mono"
                    type="number"
                    min={1}
                    style={{ width: 90 }}
                    value={cpuNprocs}
                    disabled={!isCustom}
                    onChange={(e) => setCpuNprocs(e.currentTarget.value)}
                  />
                </div>
              </div>
            </span>
          </label>

          <div className="row" style={{ marginTop: 4 }}>
            <button className="btn btn-primary" onClick={saveCpu}>
              Save CPU settings
            </button>
            {cpuSaved ? (
              <span style={{ color: "var(--ok)", fontSize: 12 }}>Saved</span>
            ) : null}
          </div>
        </div>
      </div>

      <div className="card" style={{ marginTop: 12 }}>
        <div className="field">
          <label className="label" htmlFor="api-key">
            Anthropic API key
          </label>
          <div style={{ fontSize: 12, color: "var(--muted)", marginBottom: 6 }}>
            For “Explain with Claude”. Stored in the system keyring — never in the
            project database. The call is made by the app core; the key never enters
            this window.
          </div>
          <div className="row">
            <input
              id="api-key"
              className="input mono"
              type="password"
              style={{ flex: 1 }}
              value={apiKeyInput}
              placeholder="sk-ant-…"
              autoComplete="off"
              spellCheck={false}
              onChange={(e) => setApiKeyInput(e.currentTarget.value)}
            />
            <button
              className="btn btn-primary"
              onClick={saveApiKey}
              disabled={apiKeyInput.trim() === "" || savingKey}
            >
              {savingKey ? "Saving…" : "Save"}
            </button>
            <button
              className="btn"
              onClick={deleteApiKey}
              disabled={keyState !== "stored-in-keyring"}
            >
              Delete
            </button>
            <button className="btn" onClick={checkApiKey} disabled={!canCheckKey || checkingKey}>
              {checkingKey ? "Checking…" : "Check"}
            </button>
          </div>
          <div style={{ fontSize: 12, marginTop: 2 }}>
            {keyCheck ? (
              <span style={{ color: "var(--ok)" }}>{keyCheck}</span>
            ) : keySource?.state === "stored-in-keyring" ? (
              <span style={{ color: "var(--ok)" }}>
                Stored in the system keyring (ends …{keySource.last4}).
              </span>
            ) : keySource?.state === "from-environment" ? (
              <span style={{ color: "var(--warn)" }}>
                System keyring unavailable — using{" "}
                <span className="mono">ANTHROPIC_API_KEY</span> (ends …{keySource.last4}).
              </span>
            ) : keySource?.state === "unavailable" ? (
              <span style={{ color: "var(--warn)" }}>{keySource.reason}</span>
            ) : keySource?.state === "absent" ? (
              <span style={{ color: "var(--muted)" }}>No API key stored.</span>
            ) : null}
          </div>

          {/* Explain model — options from the LIVE list of what THIS key can use (not hardcoded,
              so no menu goes stale). Only shown with a usable key. */}
          {canCheckKey ? (
            <div className="field" style={{ marginTop: 12 }}>
              <label className="label" htmlFor="anthropic-model">
                Model for “Explain with Claude”
              </label>
              <div style={{ fontSize: 12, color: "var(--muted)", marginBottom: 6 }}>
                From the models your key can use. Default{" "}
                <span className="mono">{DEFAULT_MODEL}</span> — enough for Explain; a
                price/sufficiency choice, not novelty.
              </div>
              <div className="row">
                <select
                  id="anthropic-model"
                  className="input mono"
                  style={{ flex: 1 }}
                  value={selectedModel}
                  disabled={loadingModels || models.length === 0}
                  onChange={(e) => changeModel(e.currentTarget.value)}
                >
                  {/* Keep the saved value visible even if the key can't currently reach it. */}
                  {!models.some((m) => m.id === selectedModel) ? (
                    <option value={selectedModel}>{selectedModel}</option>
                  ) : null}
                  {models.map((m) => (
                    <option key={m.id} value={m.id}>
                      {(m.display_name ?? m.id) + (m.id === DEFAULT_MODEL ? " — default" : "")}
                    </option>
                  ))}
                </select>
                <button className="btn" onClick={loadModels} disabled={loadingModels}>
                  {loadingModels ? "…" : "Refresh"}
                </button>
              </div>
              <div style={{ fontSize: 12, marginTop: 2 }}>
                {modelsError ? (
                  <span style={{ color: "var(--warn)" }}>{modelsError}</span>
                ) : selectedUnavailable ? (
                  <span style={{ color: "var(--warn)" }}>
                    Your key can’t access <span className="mono">{selectedModel}</span> — pick
                    another.
                  </span>
                ) : loadingModels ? (
                  <span style={{ color: "var(--muted)" }}>Loading models…</span>
                ) : models.length ? (
                  <span style={{ color: "var(--ok)" }}>{models.length} models available.</span>
                ) : null}
              </div>
            </div>
          ) : null}
        </div>
      </div>

      <ServersSection />
      <ReparseSection />
      </div>

      <div className="settings-col">
        <McpSection />
      </div>
      </div>

      {error ? (
        <div className="banner err" style={{ marginTop: 12 }}>
          {error}
        </div>
      ) : null}
    </div>
  );
}
