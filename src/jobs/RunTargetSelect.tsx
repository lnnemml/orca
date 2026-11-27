import type { RunTargetOption } from "./remote";

/**
 * The "Run on" select (ADR-024 o5, o27.2): Local and every server profile from `runTargetOptions`,
 * a profile that is not a run target disabled with Rust's reason in its text. `unlisted` is a kept
 * target the options do not (yet) hold — shown as its own option, never as Local (ADR-026 item 9).
 * Extracted from New Job; the fan-outs render the same control.
 */
export function RunTargetSelect({
  id,
  className = "select",
  ariaLabel,
  options,
  value,
  unlisted = null,
  disabled = false,
  onChange,
}: {
  id?: string;
  className?: string;
  ariaLabel?: string;
  options: readonly RunTargetOption[];
  /** The selected target: a profile id, or null for Local. */
  value: string | null;
  unlisted?: string | null;
  disabled?: boolean;
  onChange: (target: string | null) => void;
}) {
  return (
    <select
      id={id}
      className={className}
      aria-label={ariaLabel}
      value={value ?? ""}
      disabled={disabled}
      onChange={(e) => onChange(e.currentTarget.value || null)}
    >
      {unlisted ? <option value={unlisted}>{unlisted} — profile list not loaded</option> : null}
      {options.map((o) => (
        <option key={o.target ?? ""} value={o.target ?? ""} disabled={!o.enabled} title={o.reason ?? undefined}>
          {o.reason ? `${o.label} — ${o.reason}` : o.label}
        </option>
      ))}
    </select>
  );
}
