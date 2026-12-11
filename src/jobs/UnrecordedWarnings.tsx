/**
 * The one-line warning(s) of a create that came back without a recorded source (ADR-031 §4): one
 * warn banner per line, nothing when there is none. The text is `unrecordedWarning` /
 * `unrecordedWarnings` (`lineage.ts`).
 */
export function UnrecordedWarnings({ lines }: { lines: (string | null)[] }) {
  const shown = lines.filter((l): l is string => l !== null);
  if (shown.length === 0) return null;
  return (
    <>
      {shown.map((line, i) => (
        <div key={i} className="banner warn" style={{ marginTop: 6 }} data-testid="unrecorded-warning">
          {line}
        </div>
      ))}
    </>
  );
}
