import { useCallback, useEffect, useState } from "react";
import * as ipc from "../lib/ipc";
import type { RuleDto, RulesDto } from "../lib/ipc";
import { GhostButton, PrimaryButton, SectionLabel, Tag, inputClass, monoInputClass } from "../components/Primitives";
import type { Feedback } from "../App";

/**
 * The rule editor. Four types, because the shipped renderer only understands four: a `domain-keyword`
 * rule would be stored and then silently skipped, which is worse than not offering it.
 *
 * Order matters — the list is evaluated top to bottom — so rows move, and the preview re-renders from
 * the same function the save path uses, which is why what the user reads is what will be written.
 */

const TYPES: { id: string; label: string }[] = [
  { id: "domain-suffix", label: "Domain suffix" },
  { id: "domain", label: "Domain" },
  { id: "process", label: "Process name" },
  { id: "ip-cidr", label: "IP range" },
];

const ACTIONS: { id: string; label: string }[] = [
  { id: "PROXY", label: "Proxy" },
  { id: "DIRECT", label: "Direct" },
  { id: "REJECT", label: "Reject" },
];

const blank = (): RuleDto => ({
  kind: "domain-suffix",
  value: "",
  action: "PROXY",
  note: "",
  supported: true,
  yaml: "",
});

export function Rules({
  report,
  onSave,
  busy,
}: {
  report: Feedback | null;
  onSave: (rules: RuleDto[]) => Promise<boolean>;
  busy: boolean;
}) {
  const [data, setData] = useState<RulesDto | null>(null);
  const [rules, setRules] = useState<RuleDto[]>([]);
  const [preview, setPreview] = useState("");
  const [error, setError] = useState("");
  const [dirty, setDirty] = useState(false);

  const load = useCallback(async () => {
    try {
      const next = await ipc.readRules();
      setData(next);
      setRules(next.rules);
      setPreview(next.preview);
      setError(next.error);
    } catch (err) {
      setError(ipc.errorText(err));
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  // The preview is produced by the Rust side, so it cannot drift from what the save path writes.
  useEffect(() => {
    if (!dirty) return;
    let alive = true;
    const timer = window.setTimeout(() => {
      void ipc
        .previewRules(rules, data?.preset ?? "cn-direct")
        .then((text) => {
          if (alive) setPreview(text);
        })
        .catch(() => undefined);
    }, 120);
    return () => {
      alive = false;
      window.clearTimeout(timer);
    };
  }, [rules, dirty, data?.preset]);

  const edit = (index: number, patch: Partial<RuleDto>) => {
    setRules((list) => list.map((rule, at) => (at === index ? { ...rule, ...patch } : rule)));
    setDirty(true);
    setError("");
  };

  const move = (index: number, delta: number) => {
    const target = index + delta;
    if (target < 0 || target >= rules.length) return;
    setRules((list) => {
      const copy = [...list];
      const [moved] = copy.splice(index, 1);
      copy.splice(target, 0, moved);
      return copy;
    });
    setDirty(true);
  };

  const remove = (index: number) => {
    setRules((list) => list.filter((_, at) => at !== index));
    setDirty(true);
  };

  const add = () => {
    if (rules.length >= (data?.maxRules ?? 200)) return;
    setRules((list) => [...list, blank()]);
    setDirty(true);
  };

  const save = async () => {
    const ok = await onSave(rules);
    if (ok) {
      setDirty(false);
      await load();
    }
  };

  return (
    <div className="max-w-[880px]">
      <div className="flex items-baseline justify-between gap-6">
        <div className="min-w-0">
          <div className="text-[15px] font-medium text-ink">
            Custom rules
            <span className="ml-2 text-[11.5px] tabular-nums text-faint">
              {rules.length} / {data?.maxRules ?? 200} rules
            </span>
          </div>
          <div className="mt-1 truncate text-[11.5px] text-faint" title={data?.configPath}>
            Evaluated top to bottom, first match wins · {data?.configPath || "config not read"}
          </div>
        </div>
        <div className="flex shrink-0 items-center gap-2">
          <GhostButton onClick={add} disabled={busy || rules.length >= (data?.maxRules ?? 200)}>
            + New rule
          </GhostButton>
          <PrimaryButton onClick={() => void save()} disabled={busy || !dirty}>
            {busy ? "saving…" : dirty ? "Save rules" : "Saved"}
          </PrimaryButton>
        </div>
      </div>

      {error ? <div className="mt-3 text-[11.5px] text-bad">{error}</div> : null}

      {/* The report sits next to the button that produced it: a `pending` sentence is the honest
          answer here, and it must not be something the user has to scroll to find. */}
      {report ? (
        <div className="mt-3 max-w-[760px] text-[11.5px] leading-5 text-muted" title={report.detail}>
          {report.text}
        </div>
      ) : null}

      <div className="mt-8">
        <SectionLabel>Rule list</SectionLabel>
        <div className="mt-1 grid grid-cols-[104px_1fr_84px_1fr_56px] gap-3 border-b border-line px-1 pb-2 text-[11px] tracking-[0.04em] text-faint">
          <span>Type</span>
          <span>Value</span>
          <span>Policy</span>
          <span>Note</span>
          <span className="text-right">Order</span>
        </div>

        {rules.map((rule, index) => (
          <div
            key={index}
            className="reveal grid grid-cols-[104px_1fr_84px_1fr_56px] items-center gap-3 px-1 py-1 text-[12.5px]"
          >
            {rule.supported ? (
              <select
                value={rule.kind}
                onChange={(event) => edit(index, { kind: event.target.value })}
                className={inputClass}
              >
                {TYPES.map((type) => (
                  <option key={type.id} value={type.id}>
                    {type.label}
                  </option>
                ))}
              </select>
            ) : (
              <span className="truncate text-[11.5px] text-faint" title="The 1.1.7 renderer does not support this type; it is kept as-is on save">
                {rule.kind} · unsupported
              </span>
            )}

            <input
              value={rule.value}
              onChange={(event) => edit(index, { value: event.target.value })}
              placeholder={placeholderFor(rule.kind)}
              className={monoInputClass}
            />

            <select
              value={rule.action}
              onChange={(event) => edit(index, { action: event.target.value })}
              className={inputClass}
            >
              {ACTIONS.map((action) => (
                <option key={action.id} value={action.id}>
                  {action.label}
                </option>
              ))}
            </select>

            <input
              value={rule.note}
              onChange={(event) => edit(index, { note: event.target.value })}
              placeholder="optional"
              className={inputClass}
            />

            <span className="flex items-center justify-end gap-0.5">
              <button
                type="button"
                title="Move up"
                aria-label="Move up"
                onClick={() => move(index, -1)}
                disabled={index === 0}
                className="reveal flex h-6 w-6 items-center justify-center text-[11px] text-muted disabled:opacity-30"
              >
                ↑
              </button>
              <button
                type="button"
                title="Move down"
                aria-label="Move down"
                onClick={() => move(index, 1)}
                disabled={index === rules.length - 1}
                className="reveal flex h-6 w-6 items-center justify-center text-[11px] text-muted disabled:opacity-30"
              >
                ↓
              </button>
              <button
                type="button"
                title="Delete"
                aria-label="Delete"
                onClick={() => remove(index)}
                className="reveal flex h-6 w-6 items-center justify-center text-[11px] text-faint hover:text-bad"
              >
                ×
              </button>
            </span>
          </div>
        ))}

        {rules.length === 0 ? (
          <div className="px-1 py-3 text-[12px] text-faint">No custom rules yet; the built-in rules still apply.</div>
        ) : null}
      </div>

      <div className="mt-8">
        <div className="flex items-baseline justify-between">
          <SectionLabel>Rendered preview (read-only)</SectionLabel>
          <span className="text-[11px] text-faint">Generated server-side; it applies on save</span>
        </div>
        <pre className="mt-2 max-h-[220px] overflow-auto whitespace-pre rounded-xl bg-panel px-4 py-3 font-mono text-[11.5px] leading-5 text-body">
          {preview}
        </pre>
        <div className="mt-2 flex flex-wrap items-center gap-2 text-[11px] text-faint">
          <Tag tone="neutral">MATCH tail follows the preset</Tag>
          <span>
            {data?.preset === "direct" || data?.preset === "browser-only"
              ? "this preset ends with MATCH,DIRECT"
              : "this preset ends with MATCH,PROXY"}
          </span>
        </div>
      </div>
    </div>
  );
}

function placeholderFor(kind: string): string {
  switch (kind) {
    case "process":
      return "chrome.exe (image name only)";
    case "ip-cidr":
      return "10.20.30.0/24";
    case "domain":
      return "api.example.com";
    default:
      return "example.com";
  }
}
