import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
} from "react";
import { createPortal } from "react-dom";

import type { Group } from "../types";
import {
  childCount,
  groupPath,
  searchGroupsByPath,
  suggestDestinations,
  type DestinationOrder,
  type SourceKind,
  type SuggestionReason,
} from "./destination";

/** Why a suggestion is offered, as the row says it (ADR-030 §2.3). */
const REASON_LABEL: Record<SuggestionReason, string> = {
  source: "source job's group",
  molecule: "the molecule's group",
  recent: "recently used",
  sidebar: "open in the sidebar",
};

/** The separator between path segments — the same as `formatGroupPath`'s. */
const SEP = " › ";

export interface GroupPickerProps {
  groups: Group[];
  /** The chosen group id; `null` = no group (or the root, with `rootOptionLabel`). Controlled. */
  value: string | null;
  /** A clean group id, or `null` for the explicit "No group" / root choice. */
  onChange: (groupId: string | null) => void;
  id?: string;
  "aria-label"?: string;
  disabled?: boolean;
  /** Offer the explicit `null` choice. Default true. */
  allowUngrouped?: boolean;
  /** What the `null` choice is called where it means "the root" (the sidebar's group move:
   *  "(new project)"). Default "No group". */
  rootOptionLabel?: string;
  /** Groups never offered (the sidebar's group move: the group itself and its descendants). */
  excludeIds?: readonly string[];
  /** Say under the field when the chosen group has sub-groups. True for a job's destination;
   *  false for moving a group, where a parent is a normal target. Default true. */
  warnOnSubgroups?: boolean;
  /** The order of the search matches and the "All groups" list. `"leaves-first"` (default): childless
   *  groups first, for filing a job into a leaf. `"tree"`: a parent right before its descendants — the
   *  sidebar's group move, whose target is a parent that leaves-first would bury after every leaf. */
  order?: DestinationOrder;
  /** The VERIFIED active project's root (`useActiveProjectRootId`); search, the "All groups" list and
   *  the recents are scoped to it, and a "Search all projects" box widens search and list. `null` = all. */
  projectRootId?: string | null;
  /** Suggestion #1: the group of the job this one comes from — or, with `sourceKind="molecule"`, of
   *  the library molecule New Job was seeded with (labelled "the molecule's group"). */
  sourceGroupId?: string | null;
  /** What `sourceGroupId` is the group of. Default `"job"`. */
  sourceKind?: SourceKind;
  /** What is being filed, as the sub-group warning names it ("the job will sit beside it"). Default
   *  `"the job"`; the Molecules screen says "the molecule" / "the molecules". */
  itemNoun?: string;
  /** The last-used destinations, newest first (settings `recent_group_destinations`). */
  recent?: readonly string[];
  /** The group open in the Jobs sidebar (a suggestion, never the default). */
  sidebarGroupId?: string | null;
  /** Create a sub-group under `parentId`; resolves to the new group's id, which becomes the value.
   *  The host calls `create_group` and adds the group to `groups`. Absent: no create affordance. */
  onCreateSubgroup?: (parentId: string, name: string) => Promise<string>;
  /** False while the group list is loading or after it failed: a value missing from `groups` is
   *  then shown as itself ("‹id› — group list not loaded"), never as "No group" (ADR-026 item 9). */
  listLoaded?: boolean;
  /** Open on mount, with the search focused (the one-shot Move pickers). */
  autoOpen?: boolean;
  /** The picker closed without a pick (Esc, a click outside). */
  onDismiss?: () => void;
  /** The compact size of the spawn panels and the Move pickers. */
  compact?: boolean;
  /** The items being filed sit in DIFFERENT groups (the Molecules "Move selected…" over a mixed
   *  selection, ADR-030 "Clarifications at U3", item 7): there is no current value to keep, so the
   *  closed field says "(mixed)" and the empty-query list opens with **no active row** — Enter picks
   *  nothing until the user moves (↑/↓, the mouse) or types. `value` is ignored for the display. */
  mixed?: boolean;
}

/** One selectable row of the open picker. */
type Row =
  | { kind: "none"; section: "none" }
  | {
      kind: "group";
      section: "suggested" | "all" | "match";
      group: Group;
      path: Group[];
      childCount: number;
      reason?: SuggestionReason;
    };

const SECTION_TITLE: Record<Row["section"], string | null> = {
  none: null,
  suggested: "Suggested",
  all: "All groups",
  match: null,
};

/** A path as text: the ancestors muted, the leaf emphasised. Its text is exactly
 *  `formatGroupPath(path)` — the full path, never the leaf alone (ADR-030 §2.1). */
function PathText({ path }: { path: Group[] }) {
  const leaf = path[path.length - 1];
  return (
    <span className="group-picker-path">
      {path.slice(0, -1).map((g) => (
        <span key={g.id} className="group-picker-ancestor">
          {g.name}
          {SEP}
        </span>
      ))}
      <span className="group-picker-leaf">{leaf?.name}</span>
    </span>
  );
}

const subgroupCount = (n: number) => `${n} sub-group${n === 1 ? "" : "s"}`;

/** The panel's minimum width, its tallest and its smallest usable height, and its margin from the
 *  viewport edge (px). */
const PANEL_MIN_WIDTH = 380;
const PANEL_MAX_HEIGHT = 420;
const PANEL_MIN_HEIGHT = 140;
const EDGE = 8;

/**
 * Where the open panel goes, from the trigger's viewport rectangle: below it, or above it when there
 * is less room below than above and not enough for a comfortable list; as wide as the trigger but
 * at least 380 px, clamped to the viewport. In a window too short for either side the height is
 * floored at a usable minimum (never ≤ 0) and the panel slides over the trigger, still inside the
 * viewport — it overlaps rather than vanishes.
 */
export function panelPosition(r: DOMRect, vw: number, vh: number): CSSProperties {
  const width = Math.min(Math.max(r.width, PANEL_MIN_WIDTH), vw - 2 * EDGE);
  const left = Math.max(EDGE, Math.min(r.left, vw - width - EDGE));
  const below = vh - r.bottom - EDGE;
  const above = r.top - EDGE;
  const floor = Math.max(0, Math.min(PANEL_MIN_HEIGHT, vh - 2 * EDGE));
  const fit = (room: number) => Math.max(floor, Math.min(PANEL_MAX_HEIGHT, room - 4));
  if (below >= 240 || below >= above) {
    const maxHeight = fit(below);
    return { top: Math.max(EDGE, Math.min(r.bottom + 4, vh - EDGE - maxHeight)), left, width, maxHeight };
  }
  const maxHeight = fit(above);
  return { bottom: Math.max(EDGE, Math.min(vh - r.top + 4, vh - EDGE - maxHeight)), left, width, maxHeight };
}

/** The focusable elements of the document in tab order (DOM order; positive tabindex unused here). */
function tabbables(): HTMLElement[] {
  const sel = 'button, input, select, textarea, a[href], [tabindex]:not([tabindex="-1"])';
  return [...document.querySelectorAll<HTMLElement>(sel)].filter(
    (el) => !(el as HTMLButtonElement).disabled && el.tabIndex >= 0,
  );
}

/**
 * The destination picker (ADR-030 §2): one searchable path picker for every place a job or a
 * group is filed. Controlled and presentational — no `invoke`, no store; the host decides what a
 * pick means (`move_job`, `move_group`, the New Job draft) and owns the group list.
 *
 * Closed, it shows the chosen group's **full path**. Open, an empty query lists the suggestions
 * (source, recents, sidebar — each labelled) and then every group; a query searches the paths by
 * ordered tokens (`searchGroupsByPath`). ↑/↓ move, Enter picks, Esc closes.
 *
 * The open panel is portalled into `document.body` and positioned `fixed` from the trigger's
 * rectangle, so no scrolling or clipping ancestor (the narrow sidebar, the Jobs table) cuts it off;
 * it follows the trigger on a window resize and on a scroll of any ancestor while open.
 */
export function GroupPicker({
  groups,
  value,
  onChange,
  id,
  "aria-label": ariaLabel,
  disabled,
  allowUngrouped = true,
  rootOptionLabel,
  excludeIds,
  warnOnSubgroups = true,
  order = "leaves-first",
  projectRootId = null,
  sourceGroupId,
  sourceKind = "job",
  itemNoun = "the job",
  recent,
  sidebarGroupId,
  onCreateSubgroup,
  listLoaded = true,
  autoOpen = false,
  onDismiss,
  compact = false,
  mixed = false,
}: GroupPickerProps) {
  const [open, setOpen] = useState(autoOpen);
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const [naming, setNaming] = useState(false); // the "new sub-group" name field is shown
  const [newName, setNewName] = useState("");
  const [createBusy, setCreateBusy] = useState(false);
  const [createError, setCreateError] = useState<string | null>(null);
  // "Search all projects": widens search and the "All groups" list beyond the active project. Not
  // persisted — unchecked on every open (`close` resets it).
  const [allProjects, setAllProjects] = useState(false);
  const scopeRootId = allProjects ? null : projectRootId;
  const rootRef = useRef<HTMLDivElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const [panelStyle, setPanelStyle] = useState<CSSProperties>({});
  const triggerRef = useRef<HTMLButtonElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLUListElement>(null);
  const listId = useId();

  const noneLabel = rootOptionLabel ?? "No group";
  const valuePath = useMemo(() => (value === null ? [] : groupPath(groups, value)), [groups, value]);
  const valueListed = value !== null && valuePath.length > 0;

  const rows = useMemo<Row[]>(() => {
    const excluded = new Set(excludeIds ?? []);
    const none: Row[] = allowUngrouped ? [{ kind: "none", section: "none" }] : [];
    const q = query.trim();
    if (q !== "") {
      const matches: Row[] = searchGroupsByPath(groups, q, { projectRootId: scopeRootId, order })
        .filter((r) => !excluded.has(r.group.id))
        .map((r) => ({ kind: "group", section: "match", ...r }));
      return [...matches, ...none];
    }
    const suggested = suggestDestinations({
      sourceGroupId,
      sourceKind,
      recent: [...(recent ?? [])],
      sidebarGroupId,
      groups,
      activeProjectRootId: projectRootId,
    }).filter((s) => !excluded.has(s.groupId));
    const suggestedIds = new Set(suggested.map((s) => s.groupId));
    const suggestedRows: Row[] = suggested.map((s) => ({
      kind: "group",
      section: "suggested",
      group: groups.find((g) => g.id === s.groupId)!, // suggestDestinations keeps listed ids only
      path: groupPath(groups, s.groupId),
      childCount: childCount(groups, s.groupId),
      reason: s.reason,
    }));
    const allRows: Row[] = searchGroupsByPath(groups, "", { projectRootId: scopeRootId, order })
      .filter((r) => !excluded.has(r.group.id) && !suggestedIds.has(r.group.id))
      .map((r) => ({ kind: "group", section: "all", ...r }));
    return [...none, ...suggestedRows, ...allRows];
  }, [groups, query, excludeIds, allowUngrouped, order, projectRootId, scopeRootId, sourceGroupId, sourceKind, recent, sidebarGroupId]);

  // On open, the current value is highlighted (so Enter keeps it); a new query starts at the top. A
  // mixed selection has no current value: no row is active (-1) until the user moves or types.
  const valueIndex = mixed ? -1 : rows.findIndex((r) => (r.kind === "none" ? value === null : r.group.id === value));
  useEffect(() => {
    if (open) setActive(query.trim() === "" ? (mixed ? -1 : valueIndex >= 0 ? valueIndex : 0) : 0);
    // Only on opening, a query change and a scope change — a list that reloads must not move it.
  }, [open, query, allProjects]);

  useEffect(() => {
    if (open) searchRef.current?.focus();
  }, [open]);

  // Keep the highlighted row visible. `scrollIntoView` is absent in jsdom, hence the guard.
  useEffect(() => {
    if (!open) return;
    const el = listRef.current?.querySelector<HTMLElement>(`[data-row-index="${active}"]`);
    el?.scrollIntoView?.({ block: "nearest" });
  }, [open, active]);

  const close = (dismissed: boolean) => {
    setOpen(false);
    setQuery("");
    setNaming(false);
    setNewName("");
    setCreateError(null);
    setAllProjects(false);
    if (dismissed) onDismiss?.();
  };

  // Place the panel under (or above) the trigger, and keep it there while open: a resize, or a
  // scroll of any ancestor (capture phase — scroll does not bubble), moves the trigger. A scroll of
  // the panel's own list does not move the trigger and is ignored.
  const place = useCallback(() => {
    const r = triggerRef.current?.getBoundingClientRect();
    if (r) setPanelStyle(panelPosition(r, window.innerWidth, window.innerHeight));
  }, []);
  useLayoutEffect(() => {
    if (!open) return;
    place();
    const onScroll = (e: Event) => {
      if (e.target instanceof Node && panelRef.current?.contains(e.target)) return;
      place();
    };
    window.addEventListener("resize", place);
    window.addEventListener("scroll", onScroll, true);
    return () => {
      window.removeEventListener("resize", place);
      window.removeEventListener("scroll", onScroll, true);
    };
  }, [open, place]);

  // A click outside the picker — outside both the field and the portalled panel — closes it.
  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      const t = e.target as Node;
      if (rootRef.current?.contains(t) || panelRef.current?.contains(t)) return;
      close(true);
    };
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  });

  /**
   * Tab off the panel's last focusable element (Shift+Tab off its first) closes it without a pick
   * and moves the focus on from the TRIGGER — the panel is portalled to the end of `document.body`,
   * so the browser's own next stop would be outside the page. Tab between the panel's own controls
   * (the search, "Search all projects", "New sub-group") stays the browser's.
   */
  const onPanelKey = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key !== "Tab") return;
    const inPanel = tabbables().filter((el) => panelRef.current?.contains(el));
    const edge = e.shiftKey ? inPanel[0] : inPanel[inPanel.length - 1];
    if (document.activeElement !== edge) return;
    e.preventDefault();
    const outside = tabbables().filter((el) => !panelRef.current?.contains(el));
    const at = triggerRef.current ? outside.indexOf(triggerRef.current) : -1;
    const next = at < 0 ? undefined : outside[e.shiftKey ? at - 1 : at + 1];
    close(true);
    (next ?? triggerRef.current)?.focus();
  };

  const pick = (row: Row | undefined) => {
    if (row === undefined) return;
    onChange(row.kind === "none" ? null : row.group.id);
    close(false);
    triggerRef.current?.focus();
  };

  const onSearchKey = (e: KeyboardEvent<HTMLInputElement>) => {
    switch (e.key) {
      case "ArrowDown":
        e.preventDefault();
        setActive((i) => Math.min(i + 1, rows.length - 1));
        return;
      case "ArrowUp":
        e.preventDefault();
        setActive((i) => Math.max(i - 1, 0));
        return;
      case "Enter":
        e.preventDefault();
        pick(rows[active]);
        return;
      case "Escape":
        e.preventDefault();
        e.stopPropagation();
        close(true);
        triggerRef.current?.focus();
        return;
    }
  };

  const submitSubgroup = async () => {
    const name = newName.trim();
    if (name === "" || value === null || onCreateSubgroup === undefined || createBusy) return;
    setCreateBusy(true);
    setCreateError(null);
    try {
      const newId = await onCreateSubgroup(value, name);
      onChange(newId);
      close(false);
      triggerRef.current?.focus(); // not <body>: the name field that had the focus is gone
    } catch (err) {
      setCreateError(String(err));
    } finally {
      setCreateBusy(false);
    }
  };

  const subgroups = warnOnSubgroups && valueListed ? childCount(groups, value) : 0;
  const closedTitle = valueListed ? valuePath.map((g) => g.name).join(SEP) : undefined;

  let lastSection: Row["section"] | null = null;
  return (
    <div className={"group-picker" + (compact ? " group-picker-sm" : "")} ref={rootRef}>
      <button
        type="button"
        ref={triggerRef}
        id={id}
        className="select group-picker-trigger"
        aria-label={ariaLabel}
        aria-haspopup="listbox"
        aria-expanded={open}
        disabled={disabled}
        title={closedTitle}
        onClick={() => (open ? close(true) : setOpen(true))}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown" && !open) {
            e.preventDefault();
            setOpen(true);
          }
        }}
      >
        {mixed ? (
          <span className="group-picker-none">(mixed)</span>
        ) : value === null ? (
          <span className="group-picker-none">{noneLabel}</span>
        ) : valueListed ? (
          <PathText path={valuePath} />
        ) : (
          <span className="group-picker-none">
            {value} — {listLoaded ? "group not found" : "group list not loaded"}
          </span>
        )}
      </button>

      {subgroups > 0 ? (
        <div className="group-picker-warn" role="note">
          This group has {subgroupCount(subgroups)} — {itemNoun} will sit beside{" "}
          {subgroups === 1 ? "it, not in it" : "them, not in them"}.
        </div>
      ) : null}

      {open ? createPortal(
        <div className="group-picker-panel" ref={panelRef} style={panelStyle} onKeyDown={onPanelKey}>
          <input
            ref={searchRef}
            className="input group-picker-search"
            role="combobox"
            aria-label="Search groups by path"
            aria-expanded
            aria-controls={listId}
            aria-activedescendant={rows[active] ? `${listId}-${active}` : undefined}
            placeholder="Search by path, e.g. 2 03 sol"
            value={query}
            spellCheck={false}
            onChange={(e) => setQuery(e.currentTarget.value)}
            onKeyDown={onSearchKey}
          />
          {projectRootId !== null ? (
            // Keep the focus in the search field (mousedown), so ↑/↓/Enter go on working after a click.
            <label className="group-picker-scope" onMouseDown={(e) => e.preventDefault()}>
              <input
                type="checkbox"
                checked={allProjects}
                onChange={(e) => {
                  setAllProjects(e.currentTarget.checked);
                  searchRef.current?.focus();
                }}
              />{" "}
              Search all projects
            </label>
          ) : null}
          <ul className="group-picker-list" role="listbox" id={listId} ref={listRef}>
            {rows.map((row, i) => {
              const title = SECTION_TITLE[row.section];
              const heading =
                title !== null && row.section !== lastSection ? (
                  <li key={`h-${row.section}`} className="group-picker-section" role="presentation">
                    {title}
                  </li>
                ) : null;
              lastSection = row.section;
              return [
                heading,
                <li
                  key={row.kind === "none" ? "none" : `${row.section}-${row.group.id}`}
                  id={`${listId}-${i}`}
                  data-row-index={i}
                  role="option"
                  aria-selected={i === active}
                  className={"group-picker-row" + (i === active ? " active" : "")}
                  // Keep the focus in the search field: a pick happens on click, not on blur.
                  onMouseDown={(e) => e.preventDefault()}
                  onMouseEnter={() => setActive(i)}
                  onClick={() => pick(row)}
                >
                  {row.kind === "none" ? (
                    <span className="group-picker-none">{noneLabel}</span>
                  ) : (
                    <>
                      <PathText path={row.path} />
                      <span className="group-picker-meta">
                        {row.reason ? <span className="group-picker-reason">{REASON_LABEL[row.reason]}</span> : null}
                        {row.childCount > 0 ? <span>{subgroupCount(row.childCount)}</span> : null}
                      </span>
                    </>
                  )}
                </li>,
              ];
            })}
            {rows.every((r) => r.kind === "none") && query.trim() !== "" ? (
              <li className="group-picker-empty" role="presentation">
                No group matches “{query.trim()}”
              </li>
            ) : null}
          </ul>

          {onCreateSubgroup !== undefined && valueListed ? (
            naming ? (
              <div className="group-picker-create">
                <input
                  className="input"
                  aria-label="New sub-group name"
                  placeholder="Sub-group name…"
                  value={newName}
                  autoFocus
                  disabled={createBusy}
                  onChange={(e) => setNewName(e.currentTarget.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      e.preventDefault();
                      void submitSubgroup();
                    } else if (e.key === "Escape") {
                      e.preventDefault();
                      e.stopPropagation();
                      setNaming(false);
                      searchRef.current?.focus();
                    }
                  }}
                />
                <button type="button" className="btn btn-sm" disabled={createBusy} onClick={() => void submitSubgroup()}>
                  Create
                </button>
              </div>
            ) : (
              <button type="button" className="btn btn-sm group-picker-new" onClick={() => setNaming(true)}>
                New sub-group in «{valuePath[valuePath.length - 1].name}»…
              </button>
            )
          ) : null}
          {createError !== null ? <div className="group-picker-error">{createError}</div> : null}
        </div>,
        document.body,
      ) : null}
    </div>
  );
}
