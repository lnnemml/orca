import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

import { MoleculeViewer } from "../viewer/MoleculeViewer";
import { atomLinesToXyz } from "../viewer/xyz-format";
import { importStructureFile, IMPORT_ACCEPT } from "../viewer/import-file";
import { elementsOfAtomLines, validateChargeMultiplicity } from "../viewer/import-charge";
import { postSidecar } from "../sidecar-client";
import { formatLaptopUtc } from "../format";
import type { Group, GroupDirectCounts, Molecule } from "../types";
import { GroupSidebar } from "../groups/GroupSidebar";
import { GroupPicker } from "../groups/GroupPicker";
import type { GroupSelection } from "../groups/tree";
import { filterInProject, selectionInProject } from "../groups/projects";
import { useActiveProject, useActiveProjectRootId } from "../groups/active-project";
import { formatGroupPath, groupPath, resolveDefaultDestination } from "../groups/destination";
import { loadRecentDestinations } from "../groups/recent-destinations";
import { readDirectCounts } from "../groups/direct-counts";
import { createSubgroup } from "../groups/useGroupPicker";
import { subscribeGroupsChanged } from "../jobs/groups-changed";
import { tauriBridge } from "../jobs/live-wiring";

interface MoleculesScreenProps {
  /** Send a molecule to the New Job screen ("Use" action). */
  onUseMolecule: (mol: Molecule) => void;
  /** The Molecules sidebar's group selection — lifted to App (the screen remounts on navigation),
   *  separate from the Jobs one, not persisted. It filters the table and is the pickers' sidebar
   *  suggestion; it is never a default (ADR-030 "Clarifications at U3", item 2). */
  selection: GroupSelection;
  onSelectionChange: (sel: GroupSelection) => void;
}

/** Blank draft used by the Add Molecule form. */
interface Draft {
  name: string;
  formula: string;
  xyz: string | null;
  charge: number;
  multiplicity: number;
  tags: string;
  /** The element column of a structure imported from a FILE (which carries no charge or
   * multiplicity); `null` for any other source. While set, Save needs the explicit confirm below. */
  importedElements: string[] | null;
  /** The user ticked "confirm charge and multiplicity" for the imported structure at the CURRENT
   * values — editing either field clears it (W1-U, A12). */
  chargeConfirmed: boolean;
}

const EMPTY_DRAFT: Draft = {
  name: "",
  formula: "",
  xyz: null,
  charge: 0,
  multiplicity: 1,
  tags: "",
  importedElements: null,
  chargeConfirmed: false,
};

/** What the bulk "Move selected…" picker opens on (ADR-030 "Clarifications at U3", item 7): the one
 *  group every checked molecule shares (`null` when all are ungrouped), or `mixed` when they sit in
 *  different groups — then nothing is preselected, so a reflex Enter cannot move them all to No project. */
export function bulkMoveOrigin(
  molecules: readonly Molecule[],
  ids: ReadonlySet<string>,
): { mixed: true } | { mixed: false; groupId: string | null } {
  const gs = new Set(molecules.filter((m) => ids.has(m.id)).map((m) => m.group_id));
  if (gs.size > 1) return { mixed: true };
  const [only] = [...gs];
  return { mixed: false, groupId: only ?? null };
}

/**
 * The molecule library, filed in the same group tree as jobs (ADR-030 §5): the same `GroupSidebar`
 * beside the table (its own selection, the shared active project, no export action), the table
 * scoped by `filterInProject`, checkboxes with "Move selected…" and a per-row "Move…" through the
 * destination picker (`move_molecules`), and the Add Molecule form filing its molecule through the
 * same picker. Reagents are not listed here (`list_molecules` returns library molecules only).
 */
export function MoleculesScreen({ onUseMolecule, selection, onSelectionChange }: MoleculesScreenProps) {
  const [molecules, setMolecules] = useState<Molecule[]>([]);
  const [groups, setGroups] = useState<Group[]>([]);
  // Whether a `list_groups` has answered: until then nothing is judged against `groups`.
  const [groupsLoaded, setGroupsLoaded] = useState(false);
  // Whether the latest load failed (any part of it: molecules, groups or counts — the load is
  // all-or-nothing, so the text says "the library"): with `groupsLoaded` still false it is why Add
  // Molecule's Save is disabled, and the form's Retry loads again.
  const [groupsFailed, setGroupsFailed] = useState(false);
  // What is filed directly in each group — the delete confirmation's counts; null = not read.
  const [directCounts, setDirectCounts] = useState<readonly GroupDirectCounts[] | null>(null);
  // The last-used destinations: READ for the Add Molecule default, never written by a molecule
  // (ADR-030 "Clarifications at U3", item 1). null until read (a failed read is `[]`).
  const [recent, setRecent] = useState<string[] | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  // The molecule whose detail panel is open, by id: the panel shows the molecule as the last load
  // read it (its group path follows a move), and closes when it is gone.
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  // The active project (ADR-030 §1): only a root the last loaded list verified scopes anything.
  const projectRootId = useActiveProjectRootId();
  const projectNotice = useActiveProject((s) => s.notice);
  // The checked rows for "Move selected…" — LOCAL, not persisted. The Set is authoritative: it
  // survives a sidebar change, so its count is the whole set even when some are filtered out.
  const [checked, setChecked] = useState<Set<string>>(new Set());
  const [bulkMoving, setBulkMoving] = useState(false);
  const [movingId, setMovingId] = useState<string | null>(null);

  // Reloads overlap (a sidebar mutation, `groups:changed`, a move): only the newest load's answer
  // is applied. Every load of the group list judges the active project (its token is taken BEFORE
  // asking); a failed one judges nothing.
  const loadGen = useRef(0);
  const load = useCallback(async () => {
    const gen = ++loadGen.current;
    const token = useActiveProject.getState().beginGroupLoad();
    try {
      const [moleculeList, groupList, counts] = await Promise.all([
        invoke<Molecule[]>("list_molecules"),
        invoke<Group[]>("list_groups").catch((e: unknown) => {
          useActiveProject.getState().revalidate({ ok: false }, token);
          throw e;
        }),
        readDirectCounts(),
      ]);
      if (gen !== loadGen.current) return;
      setMolecules(moleculeList);
      setGroups(groupList);
      setGroupsLoaded(true);
      setGroupsFailed(false);
      useActiveProject.getState().revalidate({ ok: true, items: groupList }, token);
      setDirectCounts(counts);
      // A checked molecule that no longer exists (deleted) leaves the selection.
      const ids = new Set(moleculeList.map((m) => m.id));
      setChecked((prev) => ([...prev].every((id) => ids.has(id)) ? prev : new Set([...prev].filter((id) => ids.has(id)))));
    } catch (e) {
      if (gen === loadGen.current) {
        setError(String(e));
        setGroupsFailed(true);
      }
    } finally {
      if (gen === loadGen.current) setLoading(false);
    }
  }, []);

  // "Listen first, then ask" (ADR-024 o16.7): Claude's `create_group` emits `groups:changed` while
  // this screen may be open. A registration that fails is shown, and the list is read anyway.
  useEffect(() => {
    let disposed = false;
    const sub = subscribeGroupsChanged(tauriBridge, () => void load());
    void sub.ready.then(
      () => {
        if (!disposed) void load();
      },
      (e: unknown) => {
        setError(String(e));
        if (!disposed) void load();
      },
    );
    return () => {
      disposed = true;
      sub.dispose();
    };
  }, [load]);

  useEffect(() => {
    void loadRecentDestinations().then(setRecent);
  }, []);

  // Keep the selection inside what the sidebar shows (`selectionInProject`), judged once a list
  // answered — the Jobs screen's guard.
  useEffect(() => {
    if (!groupsLoaded) return;
    const next = selectionInProject(selection, projectRootId, groups);
    const same =
      next.kind === selection.kind &&
      (next.kind !== "group" || (selection.kind === "group" && next.id === selection.id));
    if (!same) onSelectionChange(next);
  }, [selection, groups, groupsLoaded, projectRootId, onSelectionChange]);

  // A project switch from this screen's switcher: the shared active project changes and THIS
  // screen's selection goes to its root ("All molecules" for all projects).
  const switchProject = useCallback(
    (rootId: string | null) => {
      void useActiveProject.getState().setActive(rootId);
      onSelectionChange(rootId === null ? { kind: "all" } : { kind: "group", id: rootId });
    },
    [onSelectionChange],
  );

  // A sub-group created in a picker joins `groups` at once, so it is shown even when the move (or
  // the create) that follows fails and no reload happens.
  const createPickerSubgroup = useCallback(async (parentId: string, name: string) => {
    const g = await createSubgroup(parentId, name);
    setGroups((prev) => (prev.some((x) => x.id === g.id) ? prev : [...prev, g]));
    return g.id;
  }, []);

  /** `move_molecules` (all or nothing); on success `done` runs and the list reloads. A failure is
   *  shown and changes nothing here — the selection stays for a retry. */
  const moveMolecules = async (ids: string[], groupId: string | null, done: () => void) => {
    try {
      await invoke("move_molecules", { ids, groupId });
      done();
      await load();
    } catch (e) {
      setError(String(e));
    }
  };

  const remove = async (id: string) => {
    try {
      await invoke("delete_molecule", { id });
      if (selectedId === id) setSelectedId(null);
      await load();
    } catch (e) {
      setError(String(e));
    }
  };

  const toggleChecked = (id: string) =>
    setChecked((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  // The project-scoped group filter (the Jobs table's, ADR-030 §5).
  const visible = filterInProject(molecules, selection, projectRootId, groups);
  const allVisibleChecked = visible.length > 0 && visible.every((m) => checked.has(m.id));
  const toggleAllVisible = () =>
    setChecked((prev) => {
      const next = new Set(prev);
      for (const m of visible) {
        if (allVisibleChecked) next.delete(m.id);
        else next.add(m.id);
      }
      return next;
    });

  // The checked molecules the current sidebar / project view hides: "Move selected" moves them too, so
  // the button says how many (ADR-030 "Clarifications at U3", item 7).
  const visibleIds = new Set(visible.map((m) => m.id));
  const hiddenChecked = [...checked].filter((id) => !visibleIds.has(id)).length;
  const bulkOrigin = bulkMoveOrigin(molecules, checked);
  const selected = selectedId === null ? null : (molecules.find((m) => m.id === selectedId) ?? null);
  const sidebarGroupId = selection.kind === "group" ? selection.id : null;
  const selectionLabel =
    selection.kind === "all"
      ? "All molecules"
      : selection.kind === "ungrouped"
        ? "No project"
        : (groups.find((g) => g.id === selection.id)?.name ?? "Group");

  return (
    <div className="screen molecules-screen">
      <div className="jobs-layout">
        <GroupSidebar
          items="molecules"
          groups={groups}
          selection={selection}
          onSelect={onSelectionChange}
          onChanged={load}
          onError={setError}
          projectRootId={projectRootId}
          onSwitchProject={switchProject}
          projectNotice={projectNotice}
          onDismissProjectNotice={() => useActiveProject.getState().dismissNotice()}
          directCounts={directCounts}
        />

        <div className="jobs-main">
          <div className="row" style={{ justifyContent: "space-between", marginBottom: 14 }}>
            <h2 className="section-title" style={{ margin: 0 }}>
              Molecules — <span className="muted">{selectionLabel}</span>
            </h2>
            <div className="row" style={{ gap: 8 }}>
              {checked.size > 0 ? (
                bulkMoving ? (
                  <div className="row" style={{ gap: 8 }}>
                    <span className="muted">Move {checked.size} to:</span>
                    <GroupPicker
                      compact
                      autoOpen
                      groups={groups}
                      value={bulkOrigin.mixed ? null : bulkOrigin.groupId}
                      mixed={bulkOrigin.mixed}
                      aria-label={`Move ${checked.size} selected molecule(s) to a group`}
                      itemNoun="the molecules"
                      sidebarGroupId={sidebarGroupId}
                      projectRootId={projectRootId}
                      onChange={(g) =>
                        moveMolecules([...checked], g, () => {
                          setChecked(new Set());
                          setBulkMoving(false);
                        })
                      }
                      onDismiss={() => setBulkMoving(false)}
                      onCreateSubgroup={createPickerSubgroup}
                    />
                    <button className="icon-btn" title="Cancel" onClick={() => setBulkMoving(false)}>
                      ✕
                    </button>
                  </div>
                ) : (
                  <>
                    <button className="btn btn-sm" onClick={() => setBulkMoving(true)}>
                      Move selected ({checked.size}
                      {hiddenChecked > 0 ? `, ${hiddenChecked} hidden` : ""})…
                    </button>
                    <button className="btn btn-sm" onClick={() => setChecked(new Set())}>
                      Clear selection
                    </button>
                  </>
                )
              ) : null}
              {/* Re-read everything — the way back after a failed load (the table and Save wait on it). */}
              <button
                className="btn"
                onClick={() => {
                  setError(null);
                  void load();
                }}
              >
                Refresh
              </button>
              <button
                className="btn btn-primary"
                onClick={() => {
                  setSelectedId(null);
                  setAdding((a) => !a);
                }}
              >
                {adding ? "Cancel" : "Add Molecule"}
              </button>
            </div>
          </div>

          {error ? <div className="banner err">{error}</div> : null}

          {adding ? (
            <AddMoleculeForm
              onSaved={async () => {
                setAdding(false);
                await load();
              }}
              onError={setError}
              destination={{
                groups,
                groupsLoaded,
                groupsFailed,
                onRetryGroups: () => {
                  setGroupsFailed(false);
                  void load();
                },
                recent,
                projectRootId,
                sidebarGroupId,
                onCreateSubgroup: createPickerSubgroup,
              }}
            />
          ) : null}

          {loading ? (
            <div className="empty">Loading…</div>
          ) : molecules.length === 0 ? (
            adding ? null : (
              <div className="empty">No saved molecules. Import from SMILES or .xyz on the New Job screen.</div>
            )
          ) : visible.length === 0 ? (
            <div className="empty">
              {selection.kind === "ungrouped" ? "No molecules without a project." : "No molecules in this group."}
            </div>
          ) : (
            <table className="jobs-table">
              <thead>
                <tr>
                  <th style={{ width: 28 }}>
                    <input
                      type="checkbox"
                      checked={allVisibleChecked}
                      onChange={toggleAllVisible}
                      title="Select all visible"
                    />
                  </th>
                  <th>Name</th>
                  <th>Formula</th>
                  <th style={{ textAlign: "right" }}>Charge</th>
                  <th>Tags</th>
                  <th>Created</th>
                  <th></th>
                </tr>
              </thead>
              <tbody>
                {visible.map((mol) => (
                  <tr
                    key={mol.id}
                    className="clickable"
                    onClick={() => setSelectedId((s) => (s === mol.id ? null : mol.id))}
                  >
                    <td onClick={(e) => e.stopPropagation()}>
                      <input
                        type="checkbox"
                        checked={checked.has(mol.id)}
                        onChange={() => toggleChecked(mol.id)}
                        title="Select to move"
                        aria-label={`Select “${mol.name}”`}
                      />
                    </td>
                    <td>{mol.name}</td>
                    <td className="mono">{mol.formula || "—"}</td>
                    <td className="mono" style={{ textAlign: "right" }}>
                      {mol.charge}
                    </td>
                    <td className="mono">{mol.tags || "—"}</td>
                    <td className="mono">{formatLaptopUtc(mol.created_at)}</td>
                    <td style={{ textAlign: "right", whiteSpace: "nowrap" }}>
                      <div className="row" style={{ gap: 8, justifyContent: "flex-end" }}>
                        <button
                          className="btn btn-primary btn-sm"
                          onClick={(e) => {
                            e.stopPropagation();
                            onUseMolecule(mol);
                          }}
                        >
                          Use
                        </button>
                        {movingId === mol.id ? (
                          // The destination picker, opened at once on the molecule's current group.
                          <span onClick={(e) => e.stopPropagation()}>
                            <GroupPicker
                              compact
                              autoOpen
                              groups={groups}
                              value={mol.group_id}
                              aria-label={`Move “${mol.name}” to a group`}
                              itemNoun="the molecule"
                              sidebarGroupId={sidebarGroupId}
                              projectRootId={projectRootId}
                              onChange={(g) => moveMolecules([mol.id], g, () => setMovingId(null))}
                              onDismiss={() => setMovingId(null)}
                              onCreateSubgroup={createPickerSubgroup}
                            />
                          </span>
                        ) : (
                          <button
                            className="btn btn-sm"
                            title="Move to a group"
                            onClick={(e) => {
                              e.stopPropagation();
                              setMovingId(mol.id);
                            }}
                          >
                            Move…
                          </button>
                        )}
                        <button
                          className="btn btn-sm"
                          onClick={(e) => {
                            e.stopPropagation();
                            remove(mol.id);
                          }}
                        >
                          Delete
                        </button>
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}

          {selected ? (
            <div className="molecule-detail">
              <div className="row" style={{ justifyContent: "space-between" }}>
                <h3 style={{ margin: "16px 0 8px" }}>{selected.name}</h3>
                <span className="muted">
                  {selected.formula || "unknown formula"} · charge {selected.charge} · mult {selected.multiplicity}
                  {selected.tags ? ` · ${selected.tags}` : ""}
                  {" · "}
                  {selected.group_id === null
                    ? "No project"
                    : formatGroupPath(groupPath(groups, selected.group_id)) || selected.group_id}
                </span>
              </div>
              <div className="viewer-panel" style={{ height: 320 }}>
                <MoleculeViewer xyzData={selected.xyz} />
              </div>
            </div>
          ) : null}
        </div>
      </div>
    </div>
  );
}

/** Where the Add Molecule form files its molecule: the screen's group list and pickers' inputs. */
export interface MoleculeDestination {
  groups: Group[];
  /** Whether `list_groups` answered (the picker shows a missing value as itself until then). */
  groupsLoaded: boolean;
  /** Whether the latest screen load failed (not necessarily `list_groups`): with `groupsLoaded` false,
   *  the form says "Couldn't load the library." and offers a Retry. */
  groupsFailed: boolean;
  /** Load the screen again (the Retry beside a failed load). */
  onRetryGroups: () => void;
  /** The last-used destinations (read only); `null` until read. */
  recent: string[] | null;
  /** The VERIFIED active project's root; `null` = all projects. */
  projectRootId: string | null;
  /** The group open in the Molecules sidebar — a suggestion, never the default. */
  sidebarGroupId: string | null;
  /** The picker's "New sub-group": `create_group`, added to the screen's list. */
  onCreateSubgroup: (parentId: string, name: string) => Promise<string>;
}

interface AddMoleculeFormProps {
  onSaved: () => void;
  onError: (msg: string) => void;
  destination: MoleculeDestination;
}

/**
 * Inline form to build and persist a new library molecule — from SMILES or an imported file. Its
 * group picker holds ADR-030 §2's New Job default (`resolveDefaultDestination`, context
 * `"molecule"`: the last-used destination in the active project → the project root → the global
 * last-used → no group) until touched; Save files the molecule where the picker shows. Last-used is
 * only read here, never written (ADR-030 "Clarifications at U3", item 1).
 */
export function AddMoleculeForm({ onSaved, onError, destination }: AddMoleculeFormProps) {
  const [draft, setDraft] = useState<Draft>(EMPTY_DRAFT);
  const [groupTouched, setGroupTouched] = useState(false);
  const [pickedGroupId, setPickedGroupId] = useState<string | null>(null);
  // The default needs both the group list and the last-used list; until then Save waits, so a
  // molecule is never filed by a default the picker had not shown yet.
  const destinationReady = destination.groupsLoaded && destination.recent !== null;
  const defaultGroupId =
    destinationReady && destination.recent !== null
      ? resolveDefaultDestination({
          context: "molecule",
          recent: destination.recent,
          groups: destination.groups,
          activeProjectRootId: destination.projectRootId,
        })
      : null;
  const groupId = groupTouched ? pickedGroupId : defaultGroupId;
  const [smiles, setSmiles] = useState("");
  const [generating, setGenerating] = useState(false);
  const [saving, setSaving] = useState(false);
  const fileInputRef = useRef<HTMLInputElement>(null);

  const set = <K extends keyof Draft>(key: K, value: Draft[K]) =>
    setDraft((d) => ({
      ...d,
      [key]: value,
      // A confirm holds for the values it was given at: changing either one asks again.
      ...(key === "charge" || key === "multiplicity" ? { chargeConfirmed: false } : {}),
    }));

  // Import a structure file: `.xyz` parsed locally, other formats converted to
  // xyz by the sidecar (see import-file.ts). Normalised into a standard xyz
  // string for the preview and for saving.
  const importFile = async (file: File) => {
    try {
      const { atomLines } = await importStructureFile(file);
      setDraft((d) => ({
        ...d,
        xyz: atomLinesToXyz(atomLines, d.name || file.name),
        name: d.name || file.name.replace(/\.[^.]+$/, ""),
        formula: "",
        // A file has no charge or multiplicity: ask, never save the form's 0 / 1 unseen (A12).
        importedElements: elementsOfAtomLines(atomLines),
        chargeConfirmed: false,
      }));
    } catch (e) {
      onError(e instanceof Error ? e.message : String(e));
    }
  };

  // Generate a 3D structure from SMILES via the sidecar (RDKit ETKDG + MMFF).
  const generateFromSmiles = async () => {
    const s = smiles.trim();
    if (!s) return;
    setGenerating(true);
    try {
      const data = await postSidecar<{
        xyz: string;
        charge: number;
        formula: string;
      }>("/smiles-to-3d", { smiles: s });
      setDraft((d) => ({
        ...d,
        xyz: data.xyz,
        formula: data.formula,
        charge: data.charge,
        name: d.name || data.formula,
        importedElements: null, // RDKit supplied the charge: no confirm step
        chargeConfirmed: false,
      }));
    } catch (e) {
      onError(e instanceof Error ? e.message : String(e));
    } finally {
      setGenerating(false);
    }
  };

  // An imported structure may be saved only once its charge and multiplicity are confirmed AND a
  // possible pair (electrons = Σ Z − charge, parity). Other sources are not gated here.
  const chargeCheck = draft.importedElements
    ? validateChargeMultiplicity(draft.importedElements, draft.charge, draft.multiplicity)
    : null;
  const needsConfirm = chargeCheck !== null;
  // An element the Z table does not know (a dummy `X`, a label like `C1`, Z > 86) leaves the parity
  // unchecked, not wrong: the user may confirm past it, with the warning shown (Anton, 2026-12-06).
  // Every other refusal still blocks.
  const parityUnchecked = chargeCheck !== null && !chargeCheck.ok && chargeCheck.reason === "unknown-element";
  const confirmable = chargeCheck !== null && (chargeCheck.ok || parityUnchecked);
  const confirmBlocked = needsConfirm && !(draft.chargeConfirmed && confirmable);

  const save = async () => {
    if (!draft.xyz) {
      onError("Generate or import a structure first");
      return;
    }
    if (confirmBlocked) {
      onError("Confirm the charge and multiplicity of the imported structure first");
      return;
    }
    if (!destinationReady) {
      onError("The group list has not loaded yet — the molecule's destination is not known");
      return;
    }
    setSaving(true);
    try {
      await invoke<Molecule>("create_molecule", {
        name: draft.name.trim() || "Untitled molecule",
        formula: draft.formula,
        xyz: draft.xyz,
        charge: draft.charge,
        multiplicity: draft.multiplicity,
        tags: draft.tags.trim(),
        groupId, // what the picker shows: the user's pick, or the default it displayed
      });
      onSaved();
    } catch (e) {
      onError(String(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="molecule-form card" style={{ maxWidth: "none" }}>
      <div className="row" style={{ gap: 16, marginBottom: 12 }}>
        <div className="field" style={{ flex: 1 }}>
          <label className="label" htmlFor="mol-name">
            Name
          </label>
          <input
            id="mol-name"
            className="input"
            placeholder="e.g. ethanol, substrate-17"
            value={draft.name}
            onChange={(e) => set("name", e.currentTarget.value)}
            spellCheck={false}
          />
        </div>
        <div className="field" style={{ width: 120 }}>
          <label className="label" htmlFor="mol-charge">
            Charge
          </label>
          <input
            id="mol-charge"
            className="input mono"
            type="number"
            value={draft.charge}
            onChange={(e) => set("charge", Number(e.currentTarget.value))}
          />
        </div>
        <div className="field" style={{ width: 120 }}>
          <label className="label" htmlFor="mol-mult">
            Multiplicity
          </label>
          <input
            id="mol-mult"
            className="input mono"
            type="number"
            min={1}
            value={draft.multiplicity}
            onChange={(e) => set("multiplicity", Number(e.currentTarget.value))}
          />
        </div>
      </div>

      {needsConfirm ? (
        <div className="charge-confirm" style={{ marginBottom: 12 }} role="group" aria-label="Confirm charge and multiplicity">
          <div className="muted">
            An imported file does not say its charge or multiplicity. Set them above, then confirm.
          </div>
          {chargeCheck.ok ? (
            <div className="muted">
              {chargeCheck.electrons} electrons — charge {draft.charge}, multiplicity {draft.multiplicity} is
              arithmetically possible (not a statement about the ground state).
            </div>
          ) : parityUnchecked ? (
            <div className="banner warn" role="status">
              {chargeCheck.message}
            </div>
          ) : (
            <div className="banner err" role="alert">
              {chargeCheck.message}
            </div>
          )}
          <label>
            <input
              type="checkbox"
              checked={draft.chargeConfirmed}
              disabled={!confirmable}
              onChange={(e) => {
                const checked = e.currentTarget.checked;
                setDraft((d) => ({ ...d, chargeConfirmed: checked }));
              }}
            />{" "}
            I confirm charge {draft.charge} and multiplicity {draft.multiplicity}
          </label>
        </div>
      ) : null}

      <div className="import-row" style={{ marginBottom: 12 }}>
        <input
          ref={fileInputRef}
          type="file"
          accept={IMPORT_ACCEPT}
          hidden
          onChange={(e) => {
            const f = e.currentTarget.files?.[0];
            if (f) importFile(f);
            e.currentTarget.value = "";
          }}
        />
        <button className="btn btn-sm" onClick={() => fileInputRef.current?.click()}>
          Import file
        </button>
        <span className="import-or">or</span>
        <input
          className="input mono import-smiles"
          placeholder="SMILES, e.g. CCO"
          value={smiles}
          onChange={(e) => setSmiles(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") generateFromSmiles();
          }}
          spellCheck={false}
        />
        <button
          className="btn btn-sm"
          onClick={generateFromSmiles}
          disabled={generating || !smiles.trim()}
        >
          {generating ? "Generating…" : "Generate 3D"}
        </button>
      </div>

      <div className="field" style={{ marginBottom: 12 }}>
        <label className="label" htmlFor="mol-group">
          Group
        </label>
        <GroupPicker
          id="mol-group"
          groups={destination.groups}
          value={groupId}
          listLoaded={destination.groupsLoaded}
          itemNoun="the molecule"
          recent={destination.recent ?? []}
          sidebarGroupId={destination.sidebarGroupId}
          projectRootId={destination.projectRootId}
          onCreateSubgroup={destination.onCreateSubgroup}
          onChange={(g) => {
            setGroupTouched(true);
            setPickedGroupId(g);
          }}
        />
      </div>

      <div className="field" style={{ marginBottom: 12 }}>
        <label className="label" htmlFor="mol-tags">
          Tags (comma-separated)
        </label>
        <input
          id="mol-tags"
          className="input"
          placeholder="substrate, reagent, fragment"
          value={draft.tags}
          onChange={(e) => set("tags", e.currentTarget.value)}
          spellCheck={false}
        />
      </div>

      <div className="viewer-panel" style={{ height: 260, marginBottom: 12 }}>
        {draft.xyz ? (
          <MoleculeViewer xyzData={draft.xyz} />
        ) : (
          <div className="viewer-empty muted">
            No structure yet — generate from SMILES or import a .xyz
          </div>
        )}
      </div>

      <div className="row" style={{ justifyContent: "flex-end" }}>
        {destination.groupsFailed && !destination.groupsLoaded ? (
          <>
            <span className="muted">Couldn't load the library.</span>
            <button className="btn btn-sm" onClick={destination.onRetryGroups}>
              Retry
            </button>
          </>
        ) : null}
        <button
          className="btn btn-primary"
          onClick={save}
          disabled={saving || !draft.xyz || confirmBlocked || !destinationReady}
        >
          {saving ? "Saving…" : "Save"}
        </button>
      </div>
    </div>
  );
}
