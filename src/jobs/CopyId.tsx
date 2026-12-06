import { useEffect, useRef, useState } from "react";

import { shortJobId } from "./job-id";

/**
 * Put `text` on the system clipboard through the webview's `navigator.clipboard`. `false` when the
 * API is absent (an insecure context, or a webview without it) or the write is refused — the caller
 * then falls back to a selectable field. Whether this API works in the app's WebKitGTK webview is
 * not measured (domain rule #10): the live gate decides, and the fallback is why it does not matter
 * for correctness.
 */
export async function copyToClipboard(text: string): Promise<boolean> {
  try {
    if (typeof navigator === "undefined" || !navigator.clipboard?.writeText) return false;
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

interface CopyIdProps {
  /** The FULL job id: what is copied. Only its first 8 characters are shown. */
  id: string;
}

/**
 * The short job id (monospace) with a copy button (W1-U, C2). The button copies the FULL id. If the
 * clipboard is unavailable or refuses, the full id appears in a read-only field, selected and
 * focused, with a "press Ctrl+C" hint — the copy then takes one keystroke. Every click is stopped
 * from reaching a clickable table row.
 */
export function CopyId({ id }: CopyIdProps) {
  const [state, setState] = useState<"idle" | "copied" | "manual">("idle");
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (state === "manual") {
      inputRef.current?.focus();
      inputRef.current?.select();
    }
    if (state === "copied") {
      const timer = setTimeout(() => setState("idle"), 1500);
      return () => clearTimeout(timer);
    }
  }, [state]);

  const copy = async () => {
    setState((await copyToClipboard(id)) ? "copied" : "manual");
  };

  return (
    <span className="job-id" onClick={(e) => e.stopPropagation()}>
      <code className="job-id-short" title={id}>
        {shortJobId(id)}
      </code>
      <button
        type="button"
        className="icon-btn job-id-copy"
        title="Copy the full job id"
        aria-label="Copy job id"
        onClick={copy}
      >
        {state === "copied" ? "✓" : "⧉"}
      </button>
      {state === "manual" ? (
        <span className="job-id-manual">
          <input
            ref={inputRef}
            className="input mono job-id-full"
            readOnly
            value={id}
            aria-label="Full job id"
            onBlur={() => setState("idle")}
          />
          <span className="muted">press Ctrl+C</span>
        </span>
      ) : null}
    </span>
  );
}
