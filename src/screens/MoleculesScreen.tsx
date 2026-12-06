import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

import { MoleculeViewer } from "../viewer/MoleculeViewer";
import { atomLinesToXyz } from "../viewer/xyz-format";
import { importStructureFile, IMPORT_ACCEPT } from "../viewer/import-file";
import { elementsOfAtomLines, validateChargeMultiplicity } from "../viewer/import-charge";
import { postSidecar } from "../sidecar-client";
import { formatLaptopUtc } from "../format";
import type { Molecule } from "../types";

interface MoleculesScreenProps {
  /** Send a molecule to the New Job screen ("Use" action). */
  onUseMolecule: (mol: Molecule) => void;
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

export function MoleculesScreen({ onUseMolecule }: MoleculesScreenProps) {
  const [molecules, setMolecules] = useState<Molecule[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<Molecule | null>(null);
  const [adding, setAdding] = useState(false);

  const load = useCallback(async () => {
    try {
      setMolecules(await invoke<Molecule[]>("list_molecules"));
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    load();
  }, [load]);

  const remove = async (id: string) => {
    try {
      await invoke("delete_molecule", { id });
      if (selected?.id === id) setSelected(null);
      await load();
    } catch (e) {
      setError(String(e));
    }
  };

  return (
    <div className="screen">
      <div
        className="row"
        style={{ justifyContent: "space-between", marginBottom: 14 }}
      >
        <h2 className="section-title" style={{ margin: 0 }}>
          Molecules
        </h2>
        <button
          className="btn btn-primary"
          onClick={() => {
            setSelected(null);
            setAdding((a) => !a);
          }}
        >
          {adding ? "Cancel" : "Add Molecule"}
        </button>
      </div>

      {error ? <div className="banner err">{error}</div> : null}

      {adding ? (
        <AddMoleculeForm
          onSaved={async () => {
            setAdding(false);
            await load();
          }}
          onError={setError}
        />
      ) : null}

      {loading ? (
        <div className="empty">Loading…</div>
      ) : molecules.length === 0 && !adding ? (
        <div className="empty">
          No saved molecules. Import from SMILES or .xyz on the New Job screen.
        </div>
      ) : molecules.length > 0 ? (
        <table className="jobs-table">
          <thead>
            <tr>
              <th>Name</th>
              <th>Formula</th>
              <th style={{ textAlign: "right" }}>Charge</th>
              <th>Tags</th>
              <th>Created</th>
              <th></th>
            </tr>
          </thead>
          <tbody>
            {molecules.map((mol) => (
              <tr
                key={mol.id}
                className="clickable"
                onClick={() =>
                  setSelected((s) => (s?.id === mol.id ? null : mol))
                }
              >
                <td>{mol.name}</td>
                <td className="mono">{mol.formula || "—"}</td>
                <td className="mono" style={{ textAlign: "right" }}>
                  {mol.charge}
                </td>
                <td className="mono">{mol.tags || "—"}</td>
                <td className="mono">{formatLaptopUtc(mol.created_at)}</td>
                <td style={{ textAlign: "right", whiteSpace: "nowrap" }}>
                  <button
                    className="btn btn-primary btn-sm"
                    onClick={(e) => {
                      e.stopPropagation();
                      onUseMolecule(mol);
                    }}
                  >
                    Use
                  </button>{" "}
                  <button
                    className="btn btn-sm"
                    onClick={(e) => {
                      e.stopPropagation();
                      remove(mol.id);
                    }}
                  >
                    Delete
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}

      {selected ? (
        <div className="molecule-detail">
          <div className="row" style={{ justifyContent: "space-between" }}>
            <h3 style={{ margin: "16px 0 8px" }}>{selected.name}</h3>
            <span className="muted">
              {selected.formula || "unknown formula"} · charge {selected.charge}{" "}
              · mult {selected.multiplicity}
              {selected.tags ? ` · ${selected.tags}` : ""}
            </span>
          </div>
          <div className="viewer-panel" style={{ height: 320 }}>
            <MoleculeViewer xyzData={selected.xyz} />
          </div>
        </div>
      ) : null}
    </div>
  );
}

interface AddMoleculeFormProps {
  onSaved: () => void;
  onError: (msg: string) => void;
}

/** Inline form to build and persist a new library molecule. */
export function AddMoleculeForm({ onSaved, onError }: AddMoleculeFormProps) {
  const [draft, setDraft] = useState<Draft>(EMPTY_DRAFT);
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
    setSaving(true);
    try {
      await invoke<Molecule>("create_molecule", {
        name: draft.name.trim() || "Untitled molecule",
        formula: draft.formula,
        xyz: draft.xyz,
        charge: draft.charge,
        multiplicity: draft.multiplicity,
        tags: draft.tags.trim(),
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
        <button
          className="btn btn-primary"
          onClick={save}
          disabled={saving || !draft.xyz || confirmBlocked}
        >
          {saving ? "Saving…" : "Save"}
        </button>
      </div>
    </div>
  );
}
