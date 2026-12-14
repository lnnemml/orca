import { useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { confirm, message } from "@tauri-apps/plugin-dialog";

import type { Group, GroupDirectCounts } from "../types";
import { exportGroup, type CopyMode } from "../export/save";
import { SiExportDialog } from "../export/SiExportDialog";
import { GroupPicker } from "./GroupPicker";
import { deleteGroupConfirmation, directCountsOf, isProjectRoot, newGroupParent, projectRoots } from "./projects";
import {
  buildGroupTree,
  collapsibleGroupIds,
  descendantGroupIds,
  filterGroupTree,
  type GroupNode,
  type GroupSelection,
} from "./tree";

interface GroupSidebarProps {
  groups: Group[];
  selection: GroupSelection;
  /** Set the active selection (lifted to App — the single source of truth). */
  onSelect: (sel: GroupSelection) => void;
  /** Reload the groups and the host's items after a mutation (create/rename/move/delete). */
  onChanged: () => void | Promise<void>;
  onError: (msg: string) => void;
  /** The VERIFIED active project's root (`useActiveProjectRootId`); `null` = all projects. */
  projectRootId: string | null;
  /** Switch project (`null` = all projects): the host sets the active project and the selection. */
  onSwitchProject: (rootId: string | null) => void;
  /** Why the stored project was dropped (a stale id), with its dismiss. */
  projectNotice?: string | null;
  onDismissProjectNotice?: () => void;
  /** What is filed directly in each group (`group_direct_counts`, read with every group reload) —
   *  the delete confirmation's job and molecule counts. `null` / absent = not known (the read failed
   *  or has not answered): the confirmation then says "any", never a fabricated 0. */
  directCounts?: readonly GroupDirectCounts[] | null;
  /** What the host screen lists (ADR-030 "Clarifications at U3", items 2–3): `"jobs"` (default) —
   *  "All jobs" and the group export action; `"molecules"` — "All molecules" and no export (group
   *  and project export stay jobs-only). */
  items?: "jobs" | "molecules";
}

/** Where an inline name field is open: under a row ("＋" sub-group), at the bottom ("＋ New group"),
 *  or beside the switcher ("＋ New project", a root). `parent` is captured when it opens. */
type Creating = { at: "row" | "bottom" | "project"; parent: string | null };

/**
 * The group tree sidebar of the Jobs and the Molecules screen (Phase 4.7.3, ADR-019; projects
 * ADR-030 §1; molecules §5). One component: `items` says what the host lists — the "All …" entry's
 * name and whether the group export action is offered (jobs only).
 *
 * At the top, the **project switcher** — a native `<select>` ("All projects", then every root) with
 * "＋ New project" beside it, and the stale-project notice under it. With a project active the tree
 * is that project's subtree with the **root as its single top node** (clicking it is the project's
 * deep filter; its row actions are the project's) and the fixed entries are "No project" only; with
 * all projects the tree is every root and the fixed entries are "All jobs" / "All molecules" and
 * "No project".
 *
 * All mutations compose the existing commands (`create_group` / `rename_group` / `move_group` /
 * `delete_group`); there is **no drag-and-drop** — moving a group uses the destination picker
 * (ADR-030 §2) with the group's own self + descendants excluded (`descendantGroupIds`, the set
 * `moveTargetsFor` removes), so it can never offer a cycle.
 */
export function GroupSidebar({
  groups,
  selection,
  onSelect,
  onChanged,
  onError,
  projectRootId,
  onSwitchProject,
  projectNotice = null,
  onDismissProjectNotice,
  directCounts = null,
  items = "jobs",
}: GroupSidebarProps) {
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  // Inline name entry (native window.prompt is unreliable in WebKitGTK; an inline
  // input mirrors ReactionsScreen). `null` = not creating.
  const [creating, setCreating] = useState<Creating | null>(null);
  const [draftName, setDraftName] = useState("");
  // Enter and the blur that follows must not create twice.
  const submitting = useRef(false);
  const [renamingId, setRenamingId] = useState<string | null>(null);
  const [renameValue, setRenameValue] = useState("");
  const [movingId, setMovingId] = useState<string | null>(null);
  // Inline export-mode chooser (mirrors the move picker). `null` = not exporting.
  const [exportingId, setExportingId] = useState<string | null>(null);
  // The "For SI…" dialog's group (ADR-021 B12 amendment). `null` = closed; a run it started goes on.
  const [siGroup, setSiGroup] = useState<Group | null>(null);

  // Name filter (W1-U): while it is non-empty the tree shows the matches and their ancestors, the
  // ancestors forced open. It never writes `collapsed`, so clearing it restores the user's own state.
  const [filter, setFilter] = useState("");

  // What the tree shows: the active project's subtree (its root the single top node), else everything.
  // The filter box and "Collapse all" operate on exactly this.
  const shownGroups =
    projectRootId === null
      ? groups
      : (() => {
          const ids = descendantGroupIds(groups, projectRootId);
          return groups.filter((g) => ids.has(g.id));
        })();
  const tree = buildGroupTree(shownGroups);
  const groupFilter = filterGroupTree(shownGroups, filter);
  // "＋ New group": under the selected group, else under the project root; neither → hidden (a new
  // root is a new project: "＋ New project").
  const bottomParent = newGroupParent(selection, projectRootId);
  const bottomParentName = groups.find((g) => g.id === bottomParent)?.name;
  const shown = (nodes: GroupNode[]) =>
    groupFilter ? nodes.filter((n) => groupFilter.visible.has(n.group.id)) : nodes;

  const toggle = (id: string) =>
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  const startCreate = (at: Creating["at"], parent: string | null) => {
    setCreating({ at, parent });
    setDraftName("");
  };

  const submitCreate = async () => {
    if (creating === null || submitting.current) return;
    const name = draftName.trim();
    if (!name) {
      setCreating(null);
      return;
    }
    submitting.current = true;
    try {
      const created = await invoke<Group>("create_group", { name, parentId: creating.parent });
      setCreating(null);
      setDraftName("");
      // Reload first, so the new root is in the list the switch is verified against.
      await onChanged();
      if (creating.at === "project") onSwitchProject(created.id);
    } catch (e) {
      onError(String(e));
    } finally {
      submitting.current = false;
    }
  };

  const submitRename = async (id: string) => {
    const name = renameValue.trim();
    if (!name) {
      setRenamingId(null);
      return;
    }
    try {
      await invoke("rename_group", { id, name });
      setRenamingId(null);
      await onChanged();
    } catch (e) {
      onError(String(e));
    }
  };

  const removeGroup = async (group: Group) => {
    const { title, message: text } = deleteGroupConfirmation(groups, group, directCountsOf(directCounts, group.id));
    const ok = await confirm(text, { title, kind: "warning" });
    if (!ok) return;
    try {
      await invoke("delete_group", { id: group.id });
      if (group.id === projectRootId) {
        // The active project is gone by the user's own hand: all projects, no notice.
        onSwitchProject(null);
      } else if (selection.kind === "group" && selection.id === group.id) {
        // If the deleted group was selected, fall back to "All jobs" (the project's root, if any).
        onSelect({ kind: "all" });
      }
      await onChanged();
    } catch (e) {
      onError(String(e));
    }
  };

  const runExport = async (group: Group, mode: CopyMode) => {
    setExportingId(null);
    try {
      const path = await exportGroup(group.id, mode);
      if (path) {
        await message(`Exported “${group.name}” to:\n${path}`, {
          title: "Export complete",
        });
      }
    } catch (e) {
      onError(String(e));
    }
  };

  const submitMove = async (id: string, newParentId: string | null) => {
    try {
      await invoke("move_group", { id, newParentId });
      setMovingId(null);
      await onChanged();
    } catch (e) {
      onError(String(e));
    }
  };

  const renderNode = (node: GroupNode, depth: number) => {
    const { group } = node;
    const children = shown(node.children);
    const hasChildren = children.length > 0;
    const isCollapsed = groupFilter ? !groupFilter.expand.has(group.id) : collapsed.has(group.id);
    const isSelected = selection.kind === "group" && selection.id === group.id;

    return (
      <div key={group.id}>
        <div
          className={"group-row" + (isSelected ? " selected" : "")}
          style={{ paddingLeft: 8 + depth * 14 }}
        >
          <button
            className="group-twisty"
            onClick={() => hasChildren && !groupFilter && toggle(group.id)}
            style={{ visibility: hasChildren ? "visible" : "hidden" }}
            title={groupFilter ? "Clear the filter to expand or collapse" : isCollapsed ? "Expand" : "Collapse"}
          >
            {isCollapsed ? "▶" : "▼"}
          </button>

          {renamingId === group.id ? (
            <input
              className="input group-rename"
              value={renameValue}
              autoFocus
              onChange={(e) => setRenameValue(e.currentTarget.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") submitRename(group.id);
                if (e.key === "Escape") setRenamingId(null);
              }}
              onBlur={() => submitRename(group.id)}
            />
          ) : (
            <button
              className="group-name"
              onClick={() => onSelect({ kind: "group", id: group.id })}
              title={group.name}
            >
              {group.name}
            </button>
          )}

          <span className="group-actions">
            <button
              className="icon-btn"
              title="New subgroup"
              onClick={() => startCreate("row", group.id)}
            >
              ＋
            </button>
            <button
              className="icon-btn"
              title="Rename"
              onClick={() => {
                setRenamingId(group.id);
                setRenameValue(group.name);
              }}
            >
              ✎
            </button>
            <button
              className="icon-btn"
              title="Move to…"
              onClick={() => setMovingId(movingId === group.id ? null : group.id)}
            >
              ⇄
            </button>
            {items === "jobs" ? (
              <button
                className="icon-btn"
                title="Export…"
                onClick={() => setExportingId(exportingId === group.id ? null : group.id)}
              >
                ⭳
              </button>
            ) : null}
            <button
              className="icon-btn"
              title={isProjectRoot(groups, group.id) ? "Delete project" : "Delete group"}
              onClick={() => removeGroup(group)}
            >
              🗑
            </button>
          </span>
        </div>

        {items === "jobs" && exportingId === group.id ? (
          <div className="group-export" style={{ paddingLeft: 8 + depth * 14 + 20 }}>
            <span className="muted">Export:</span>
            <button className="btn btn-sm" onClick={() => runExport(group, "curated")}>
              Curated…
            </button>
            <button className="btn btn-sm" onClick={() => runExport(group, "full")}>
              Full…
            </button>
            <button
              className="btn btn-sm"
              title="Codes, a nested tree, INDEX.csv and the optimised geometries for a paper's SI"
              onClick={() => {
                setExportingId(null);
                setSiGroup(group);
              }}
            >
              For SI…
            </button>
            <button className="icon-btn" title="Cancel" onClick={() => setExportingId(null)}>
              ✕
            </button>
          </div>
        ) : null}

        {movingId === group.id ? (
          <div className="group-move" style={{ paddingLeft: 8 + depth * 14 + 20 }}>
            <span className="muted">Move to:</span>
            {/* The current location is the value; the root is "(new project)" (ADR-030 §1). A
                parent is a normal target for a group, so no sub-group warning and a
                tree order (a parent before its descendants, not after every leaf). */}
            <GroupPicker
              compact
              autoOpen
              groups={groups}
              value={group.parent_id}
              aria-label={`Move “${group.name}” to`}
              projectRootId={projectRootId}
              excludeIds={[...descendantGroupIds(groups, group.id)]}
              rootOptionLabel="(new project)"
              warnOnSubgroups={false}
              order="tree"
              onChange={(target) => submitMove(group.id, target)}
              onDismiss={() => setMovingId(null)}
            />
            <button className="icon-btn" title="Cancel" onClick={() => setMovingId(null)}>
              ✕
            </button>
          </div>
        ) : null}

        {creating?.at === "row" && creating.parent === group.id ? (
          <div className="group-create" style={{ paddingLeft: 8 + depth * 14 + 20 }}>
            <input
              className="input"
              placeholder="Subgroup name…"
              value={draftName}
              autoFocus
              onChange={(e) => setDraftName(e.currentTarget.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") submitCreate();
                if (e.key === "Escape") setCreating(null);
              }}
              onBlur={submitCreate}
            />
          </div>
        ) : null}

        {hasChildren && !isCollapsed
          ? children.map((c) => renderNode(c, depth + 1))
          : null}
      </div>
    );
  };

  return (
    <aside className="group-sidebar">
      <div className="group-project">
        <select
          className="select"
          aria-label="Project"
          value={projectRootId ?? ""}
          onChange={(e) => onSwitchProject(e.currentTarget.value === "" ? null : e.currentTarget.value)}
        >
          <option value="">All projects</option>
          {projectRoots(groups).map((r) => (
            <option key={r.id} value={r.id}>
              {r.name}
            </option>
          ))}
        </select>
        {creating?.at === "project" ? null : (
          <button className="btn btn-sm" title="Create a project (a root group)" onClick={() => startCreate("project", null)}>
            ＋ New project
          </button>
        )}
      </div>
      {creating?.at === "project" ? (
        <div className="group-create">
          <input
            className="input"
            placeholder="Project name…"
            aria-label="New project name"
            value={draftName}
            autoFocus
            onChange={(e) => setDraftName(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") submitCreate();
              if (e.key === "Escape") setCreating(null);
            }}
            onBlur={submitCreate}
          />
        </div>
      ) : null}
      {projectNotice ? (
        <div className="banner warn group-project-notice" role="status">
          <span>{projectNotice}</span>
          {onDismissProjectNotice ? (
            <button className="icon-btn" title="Dismiss" onClick={onDismissProjectNotice}>
              ✕
            </button>
          ) : null}
        </div>
      ) : null}

      <div className="group-special">
        {projectRootId === null ? (
          <button
            className={"group-row special" + (selection.kind === "all" ? " selected" : "")}
            onClick={() => onSelect({ kind: "all" })}
          >
            {items === "jobs" ? "All jobs" : "All molecules"}
          </button>
        ) : null}
        <button
          className={"group-row special" + (selection.kind === "ungrouped" ? " selected" : "")}
          onClick={() => onSelect({ kind: "ungrouped" })}
          title={`${items === "jobs" ? "Jobs" : "Molecules"} filed in no group (whatever project is active)`}
        >
          No project
        </button>
      </div>

      <div className="group-filter">
        <input
          className="input"
          type="text"
          placeholder="Filter groups…"
          aria-label="Filter groups"
          value={filter}
          onChange={(e) => setFilter(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape") setFilter("");
          }}
          spellCheck={false}
        />
        {filter !== "" ? (
          <button className="icon-btn" title="Clear the filter" onClick={() => setFilter("")}>
            ✕
          </button>
        ) : null}
        <button
          className="btn btn-sm"
          title={groupFilter ? "Clear the filter first" : "Collapse every group"}
          disabled={groupFilter !== null}
          onClick={() => setCollapsed(collapsibleGroupIds(shownGroups))}
        >
          Collapse all
        </button>
      </div>

      <div className="group-tree">
        {groupFilter && groupFilter.visible.size === 0 ? (
          <div className="group-no-match muted">No groups match</div>
        ) : (
          shown(tree).map((n) => renderNode(n, 0))
        )}
      </div>

      {creating?.at === "bottom" ? (
        <div className="group-create">
          <input
            className="input"
            placeholder="Group name…"
            aria-label="New group name"
            value={draftName}
            autoFocus
            onChange={(e) => setDraftName(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") submitCreate();
              if (e.key === "Escape") setCreating(null);
            }}
            onBlur={submitCreate}
          />
        </div>
      ) : bottomParent !== null && bottomParentName !== undefined ? (
        <button className="btn btn-sm group-new" onClick={() => startCreate("bottom", bottomParent)}>
          ＋ New group in «{bottomParentName}»
        </button>
      ) : null}

      {siGroup !== null ? (
        <SiExportDialog group={siGroup} isRoot={isProjectRoot(groups, siGroup.id)} onClose={() => setSiGroup(null)} />
      ) : null}
    </aside>
  );
}
