/**
 * The fan-outs' React side (ADR-024 o27.2, o27.12.3): the "Run on" choice with the source job's
 * target preselected, the control that shows it, and the children's remote records. The pure rules
 * are `fanout.ts` / `fanout-children.ts` / `remote.ts`; nothing here writes a setting.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import type { Job, RemoteState, ServerProfile } from "../types";
import { fittedMaxcore, LOCAL_TARGET_NAME, submitChild, type FanoutDeps, type FanoutTarget } from "./fanout";
import { tauriBridge, trackRemoteStates, type Bridge } from "./live-wiring";
import { resolveSourceTarget, runTargetOptions, type HeldRemoteState, type RunTargetOption } from "./remote";
import { RunTargetSelect } from "./RunTargetSelect";

/** A fan-out's "Run on" choice (o27.2). */
export interface FanoutTargetChoice {
  options: RunTargetOption[];
  /** The select's value: a profile id, or null for Local. */
  value: string | null;
  /** A user choice: it wins over a preselect still to come. */
  choose(target: string | null): void;
  /** The profile list could not be read: the choice is Local only. */
  error: string | null;
  /** The choice **now**, as `runFanout` takes it — read once, at the click. */
  read(): FanoutTarget;
}

/** "runs on <profile>" / "runs locally on this machine" (o27.7). */
export function runsOnText(target: FanoutTarget): string {
  return target.target === null ? "runs locally on this machine" : `runs on ${target.name}`;
}

/**
 * The "Run on" choice of a fan-out whose source job ran on `sourceBackendId` (o27.2): the options
 * are `runTargetOptions(list_server_profiles)`; the source's target is preselected while it is an
 * enabled option (`resolveSourceTarget`), else Local; a choice made while the list loads wins; a
 * failed load leaves Local with the error. Writes nothing — not `last_run_target`.
 */
export function useFanoutTarget(
  sourceBackendId: string | null | undefined,
  bridge: Pick<Bridge, "invoke"> = tauriBridge,
): FanoutTargetChoice {
  const [profiles, setProfiles] = useState<ServerProfile[]>([]);
  const [value, setValue] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const touched = useRef(false);
  // The click reads these, never a render's closure (a choice made just before the click counts).
  const valueRef = useRef<string | null>(null);
  const profilesRef = useRef<ServerProfile[]>([]);

  useEffect(() => {
    let live = true;
    bridge.invoke<ServerProfile[]>("list_server_profiles").then(
      (list) => {
        if (!live) return;
        // An answer that is not a list is a failed read: Local only, with the reason (never a crash).
        if (!Array.isArray(list)) {
          setError("Could not list the server profiles: the answer is not a list");
          return;
        }
        profilesRef.current = list;
        setProfiles(list);
        setError(null);
        if (!touched.current) {
          const preselect = resolveSourceTarget(runTargetOptions(list), sourceBackendId ?? null);
          valueRef.current = preselect;
          setValue(preselect);
        }
      },
      (e) => {
        if (live) setError(`Could not list the server profiles: ${String(e)}`);
      },
    );
    return () => {
      live = false;
    };
  }, [bridge, sourceBackendId]);

  const options = useMemo(() => runTargetOptions(profiles), [profiles]);
  const choose = useCallback((target: string | null) => {
    touched.current = true;
    valueRef.current = target;
    setValue(target);
  }, []);
  const read = useCallback((): FanoutTarget => {
    const target = valueRef.current;
    if (target === null) return { target: null, name: LOCAL_TARGET_NAME };
    return { target, name: profilesRef.current.find((p) => p.id === target)?.name ?? target };
  }, []);
  return { options, value, choose, error, read };
}

/** The "Run on" control beside a fan-out's trigger, with the profile-load error and where it runs. */
export function FanoutRunOn({ choice, disabled = false }: { choice: FanoutTargetChoice; disabled?: boolean }) {
  return (
    <>
      <label className="scan-control" title="Where the fan-out's job(s) run (ADR-024 o27)">
        run on
        <RunTargetSelect
          className="select select-sm"
          ariaLabel="Run the fan-out on"
          options={choice.options}
          value={choice.value}
          disabled={disabled}
          onChange={choice.choose}
        />
      </label>
      <span className="muted" data-testid="fanout-runs-on">
        {runsOnText(choice.read())}
      </span>
      {choice.error ? (
        <span className="banner err" role="alert">
          {choice.error}
        </span>
      ) : null}
    </>
  );
}

/**
 * The remote records of `ids` (o27.12.3), as JobsScreen and the detail hold them: one
 * `trackRemoteStates` listener for the component's life, a read of each id whenever the set changes.
 */
export function useRemoteRecords(ids: readonly string[], bridge: Bridge = tauriBridge): ReadonlyMap<string, RemoteState | null> {
  const [held, setHeld] = useState<ReadonlyMap<string, HeldRemoteState>>(new Map());
  const [, setError] = useState<string | null>(null);
  const tracker = useRef<ReturnType<typeof trackRemoteStates> | null>(null);
  useEffect(() => {
    const t = trackRemoteStates(bridge, setHeld, setError);
    tracker.current = t;
    return () => {
      t.dispose();
      tracker.current = null;
    };
  }, [bridge]);
  const key = ids.join("\n");
  useEffect(() => {
    if (key === "") return;
    void tracker.current?.read(key.split("\n"));
  }, [key]);
  return useMemo(() => {
    const out = new Map<string, RemoteState | null>();
    for (const [id, h] of held) out.set(id, h.state);
    return out;
  }, [held]);
}

/** The Tauri side of `runFanout`'s dependencies — the gated fit, `submitChild`, `get_job` — around
 *  the fan-out's own group assignment; the caller adds its `create`. */
export function tauriFanoutDeps(
  assignGroup: (id: string) => Promise<void>,
  bridge: Pick<Bridge, "invoke"> = tauriBridge,
): Omit<FanoutDeps, "create"> {
  return {
    fit: async (target) => (await fittedMaxcore(target, bridge)).mib,
    assignGroup,
    submit: (id, target) => submitChild(id, target, (i, t) => bridge.invoke("submit_job", { id: i, target: t })),
    getJob: (id) => bridge.invoke<Job>("get_job", { id }),
  };
}
