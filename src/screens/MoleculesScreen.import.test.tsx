// @vitest-environment jsdom
/**
 * A12: an xyz import must not save its charge 0 / multiplicity 1 unseen. The Molecules add-form gates
 * Save on an explicit confirm AND a possible (charge, multiplicity) pair; the SMILES path is not gated.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

const invokeMock = vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args) }));
vi.mock("../viewer/MoleculeViewer", () => ({ MoleculeViewer: () => null }));
const postSidecarMock = vi.fn();
vi.mock("../sidecar-client", () => ({ postSidecar: (...a: unknown[]) => postSidecarMock(...a) }));

import { AddMoleculeForm } from "./MoleculesScreen";

const CH3 = "4\nmethyl\nC 0 0 0\nH 1 0 0\nH 0 1 0\nH 0 0 1\n";
const H2 = "2\nh2\nH 0 0 0\nH 0.74 0 0\n";
const WATER = "3\nwater\nO 0 0 0\nH 0.96 0 0\nH -0.24 0.93 0\n";

function mount() {
  const onSaved = vi.fn();
  const onError = vi.fn();
  // The destination (ADR-030 U3): a loaded, empty group list and no last-used → "No group".
  const destination = {
    groups: [],
    groupsLoaded: true,
    groupsFailed: false,
    onRetryGroups: vi.fn(),
    recent: [],
    projectRootId: null,
    sidebarGroupId: null,
    onCreateSubgroup: vi.fn(),
  };
  const view = render(<AddMoleculeForm onSaved={onSaved} onError={onError} destination={destination} />);
  return { onSaved, onError, ...view };
}

async function importXyz(container: HTMLElement, text: string, name = "mol.xyz") {
  const input = container.querySelector('input[type="file"]') as HTMLInputElement;
  const file = new File([text], name, { type: "chemical/x-xyz" });
  fireEvent.change(input, { target: { files: [file] } });
  await screen.findByRole("group", { name: "Confirm charge and multiplicity" });
}

const save = () => screen.getByRole("button", { name: "Save" }) as HTMLButtonElement;
const confirmBox = () => screen.getByRole("checkbox") as HTMLInputElement;
const charge = () => screen.getByLabelText("Charge") as HTMLInputElement;
const mult = () => screen.getByLabelText("Multiplicity") as HTMLInputElement;

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockResolvedValue({});
  postSidecarMock.mockReset();
});
afterEach(cleanup);

describe("Molecules xyz import — charge and multiplicity are confirmed, never defaulted", () => {
  it("Save stays disabled after an import until the confirm is ticked", async () => {
    const { container } = mount();
    await importXyz(container, WATER);
    expect(save().disabled).toBe(true); // 0 / 1 is possible for water, but nobody confirmed it
    fireEvent.click(confirmBox());
    expect(save().disabled).toBe(false);
  });

  it("a parity mismatch blocks: no confirm possible, Save disabled, the reason shown", async () => {
    const { container } = mount();
    await importXyz(container, CH3); // 9 electrons, multiplicity 1 is impossible
    expect(screen.getByRole("alert").textContent).toMatch(/9 electrons \(odd\)/);
    expect(confirmBox().disabled).toBe(true);
    fireEvent.click(confirmBox()); // a click on the disabled box must change nothing
    expect(save().disabled).toBe(true);
  });

  it("fixing the multiplicity clears the message but still needs a fresh confirm", async () => {
    const { container } = mount();
    await importXyz(container, CH3);
    fireEvent.change(mult(), { target: { value: "2" } });
    expect(screen.queryByRole("alert")).toBeNull();
    expect(save().disabled).toBe(true);
    fireEvent.click(confirmBox());
    expect(save().disabled).toBe(false);
  });

  it("any later edit of charge or multiplicity clears the confirm", async () => {
    const { container } = mount();
    await importXyz(container, WATER);
    fireEvent.click(confirmBox());
    expect(save().disabled).toBe(false);
    fireEvent.change(charge(), { target: { value: "1" } }); // 9 electrons now: needs doublet
    expect(confirmBox().checked).toBe(false);
    expect(save().disabled).toBe(true);
  });

  it("saves the confirmed values", async () => {
    const { container, onSaved } = mount();
    await importXyz(container, CH3);
    fireEvent.change(mult(), { target: { value: "2" } });
    fireEvent.click(confirmBox());
    fireEvent.click(save());
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
    expect(invokeMock).toHaveBeenCalledWith("create_molecule", expect.objectContaining({ charge: 0, multiplicity: 2 }));
  });

  it("the SMILES path is not gated", async () => {
    postSidecarMock.mockResolvedValue({ xyz: WATER, charge: 0, formula: "H2O" });
    mount();
    fireEvent.change(screen.getByPlaceholderText("SMILES, e.g. CCO"), { target: { value: "O" } });
    fireEvent.click(screen.getByRole("button", { name: "Generate 3D" }));
    await waitFor(() => expect(save().disabled).toBe(false));
    expect(screen.queryByRole("group", { name: "Confirm charge and multiplicity" })).toBeNull();
  });

  it("a re-import resets the confirm: the new structure must be confirmed again", async () => {
    const { container } = mount();
    await importXyz(container, WATER);
    fireEvent.click(confirmBox());
    expect(save().disabled).toBe(false);
    const input = container.querySelector('input[type="file"]') as HTMLInputElement;
    fireEvent.change(input, { target: { files: [new File([H2], "h2.xyz")] } });
    await screen.findByText(/^2 electrons/); // the form now describes the second file
    expect(confirmBox().checked).toBe(false);
    expect(save().disabled).toBe(true);
  });

  it("an import after a SMILES generation is gated (the SMILES save was ungated, this one is not)", async () => {
    postSidecarMock.mockResolvedValue({ xyz: WATER, charge: 0, formula: "H2O" });
    const { container } = mount();
    fireEvent.change(screen.getByPlaceholderText("SMILES, e.g. CCO"), { target: { value: "O" } });
    fireEvent.click(screen.getByRole("button", { name: "Generate 3D" }));
    await waitFor(() => expect(save().disabled).toBe(false));
    await importXyz(container, CH3);
    expect(save().disabled).toBe(true);
    expect(screen.getByRole("group", { name: "Confirm charge and multiplicity" })).toBeTruthy();
  });
});

describe("Molecules xyz import — an element the table does not know warns, it does not block", () => {
  // Anton, 2026-12-06: the parity is unchecked, not wrong; he may confirm past it.
  const WATER_X = "4\nwater + dummy\nO 0 0 0\nH 0.96 0 0\nH -0.24 0.93 0\nX 5 5 5\n";

  it("shows the warning naming the symbols; Save needs the tick, then works", async () => {
    const { container } = mount();
    await importXyz(container, WATER_X);
    const warning = screen.getByRole("status");
    expect(warning.textContent).toMatch(/unrecognised element\(s\): X/i);
    expect(warning.textContent).toMatch(/parity of charge and multiplicity is not checked/);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(confirmBox().disabled).toBe(false);
    expect(save().disabled).toBe(true);
    fireEvent.click(confirmBox());
    expect(save().disabled).toBe(false);
  });

  it("names every unrecognised symbol (numbered labels, Z > 86)", async () => {
    const { container } = mount();
    await importXyz(container, "3\nlabels\nC1 0 0 0\nU 1 0 0\nH 0 1 0\n");
    expect(screen.getByRole("status").textContent).toMatch(/C1, U/);
  });

  it("an unknown element does not excuse a multiplicity that is not a whole number", async () => {
    const { container } = mount();
    await importXyz(container, WATER_X);
    fireEvent.change(mult(), { target: { value: "0" } });
    expect(screen.getByRole("alert").textContent).toMatch(/whole number/);
    expect(confirmBox().disabled).toBe(true);
    expect(save().disabled).toBe(true);
  });

  it("a known-element parity mismatch still blocks (the warning is only for unknown elements)", async () => {
    const { container } = mount();
    await importXyz(container, CH3);
    expect(screen.queryByRole("status")).toBeNull();
    expect(screen.getByRole("alert")).toBeTruthy();
    expect(save().disabled).toBe(true);
  });
});
