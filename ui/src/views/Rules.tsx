import { useCallback, useEffect, useState } from "react";
import * as ipc from "../lib/ipc";
import type { RuleDto, RulesDto } from "../lib/ipc";
import { useI18n } from "../lib/i18n";
import type { MessageKey, Translate } from "../lib/i18n";
import { GhostButton, PrimaryButton, SectionLabel, Tag, inputClass, monoInputClass } from "../components/Primitives";
import type { Feedback } from "../App";

/**
 * The rule editor. Four types, because the shipped renderer only understands four: a `domain-keyword`
 * rule would be stored and then silently skipped, which is worse than not offering it.
 *
 * Order matters — the list is evaluated top to bottom — so rows move, and the preview re-renders from
 * the same function the save path uses, which is why what the user reads is what will be written.
 */

const TYPES: { id: string; key: MessageKey }[] = [
  { id: "domain-suffix", key: "rules.type.domainSuffix" },
  { id: "domain", key: "rules.type.domain" },
  { id: "process", key: "rules.type.process" },
  { id: "ip-cidr", key: "rules.type.ip" },
];

const ACTIONS: { id: string; key: MessageKey }[] = [
  { id: "PROXY", key: "rules.action.proxy" },
  { id: "DIRECT", key: "rules.action.direct" },
  { id: "REJECT", key: "rules.action.reject" },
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
  const { t } = useI18n();
  const [data, setData] = useState<RulesDto | null>(null);
  const [rules, setRules] = useState<RuleDto[]>([]);
  const [preview, setPreview] = useState("");
  const [previewOpen, setPreviewOpen] = useState(false);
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
    <div className="w-full">
      <div className="top-row">
        <div className="min-w-0">
          <div className="text-[15px] font-medium text-ink">
            {t("rules.title")}
            <span className="ml-2 text-[11.5px] tabular-nums text-faint">
              {t("rules.count", { n: rules.length, max: data?.maxRules ?? 200 })}
            </span>
          </div>
          <div className="mt-1 truncate text-[11.5px] text-faint" title={data?.configPath}>
            {t("rules.orderShort")}
          </div>
        </div>
        <div className="ml-auto flex shrink-0 items-center gap-2">
          <GhostButton onClick={add} disabled={busy || rules.length >= (data?.maxRules ?? 200)}>
            {t("rules.new")}
          </GhostButton>
          <PrimaryButton onClick={() => void save()} disabled={busy || !dirty}>
            {busy ? t("common.saving") : dirty ? t("rules.save") : t("rules.saved")}
          </PrimaryButton>
        </div>
      </div>

      {error ? <div className="mb-3 text-[11.5px] text-bad">{error}</div> : null}

      {/* The report sits next to the button that produced it: a `pending` sentence is the honest
          answer here, and it must not be something the user has to scroll to find. */}
      {report ? (
        <div className="mb-3 max-w-[760px] text-[11.5px] leading-5 text-muted" title={report.detail}>
          {report.text}
        </div>
      ) : null}

      <section className="atlas-glass mb-4 p-5">
        <SectionLabel>{t("rules.list")}</SectionLabel>
        <div className="mt-1 grid grid-cols-[104px_1fr_84px_1fr_56px] gap-3 border-b border-line px-3 pb-2.5 text-[11px] font-semibold text-muted">
          <span>{t("rules.colType")}</span>
          <span>{t("rules.colValue")}</span>
          <span>{t("rules.colPolicy")}</span>
          <span>{t("rules.colNote")}</span>
          <span className="text-right">{t("rules.colOrder")}</span>
        </div>

        {rules.map((rule, index) => (
          <div
            key={index}
            className="reveal grid grid-cols-[104px_1fr_84px_1fr_56px] items-center gap-3 border-b border-line px-3 py-[9px] text-[12.5px]"
          >
            {rule.supported ? (
              <select
                value={rule.kind}
                onChange={(event) => edit(index, { kind: event.target.value })}
                className={inputClass}
              >
                {TYPES.map((type) => (
                  <option key={type.id} value={type.id}>
                    {t(type.key)}
                  </option>
                ))}
              </select>
            ) : (
              <span className="truncate text-[11.5px] text-faint" title={t("rules.unsupportedTitle")}>
                {rule.kind} · {t("rules.unsupported")}
              </span>
            )}

            <input
              value={rule.value}
              onChange={(event) => edit(index, { value: event.target.value })}
              placeholder={placeholderFor(rule.kind, t)}
              className={monoInputClass}
            />

            <select
              value={rule.action}
              onChange={(event) => edit(index, { action: event.target.value })}
              className={inputClass}
            >
              {ACTIONS.map((action) => (
                <option key={action.id} value={action.id}>
                  {t(action.key)}
                </option>
              ))}
            </select>

            <input
              value={rule.note}
              onChange={(event) => edit(index, { note: event.target.value })}
              placeholder={t("rules.notePlaceholder")}
              className={inputClass}
            />

            <span className="flex items-center justify-end gap-0.5">
              <button
                type="button"
                title={t("rules.moveUp")}
                aria-label={t("rules.moveUp")}
                onClick={() => move(index, -1)}
                disabled={index === 0}
                className="reveal flex h-6 w-6 items-center justify-center text-[11px] text-muted disabled:opacity-30"
              >
                ↑
              </button>
              <button
                type="button"
                title={t("rules.moveDown")}
                aria-label={t("rules.moveDown")}
                onClick={() => move(index, 1)}
                disabled={index === rules.length - 1}
                className="reveal flex h-6 w-6 items-center justify-center text-[11px] text-muted disabled:opacity-30"
              >
                ↓
              </button>
              <button
                type="button"
                title={t("rules.delete")}
                aria-label={t("rules.delete")}
                onClick={() => remove(index)}
                className="reveal flex h-6 w-6 items-center justify-center text-[11px] text-faint hover:text-bad"
              >
                ×
              </button>
            </span>
          </div>
        ))}

        {rules.length === 0 ? (
          <div className="px-1 py-3 text-[12px] text-faint">{t("rules.empty")}</div>
        ) : null}
      </section>

      <section className="card">
        <button
          type="button"
          onClick={() => setPreviewOpen((value) => !value)}
          aria-expanded={previewOpen}
          className="flex w-full items-baseline justify-between"
        >
          <SectionLabel>{t("rules.preview")}</SectionLabel>
          <span className="text-[11px] text-faint">
            {previewOpen ? "▾" : "▸"} {t("rules.previewHint")}
          </span>
        </button>
        {previewOpen ? (
          <>
            <pre className="mt-2 max-h-[220px] overflow-auto whitespace-pre rounded-xl bg-panel px-4 py-3 font-mono text-[11.5px] leading-5 text-body">
              {preview}
            </pre>
            <div className="mt-2 flex flex-wrap items-center gap-2 text-[11px] text-faint">
              <Tag tone="neutral">{t("rules.matchTail")}</Tag>
              <span>
                {data?.preset === "direct" || data?.preset === "browser-only"
                  ? t("rules.tailDirect")
                  : t("rules.tailProxy")}
              </span>
            </div>
          </>
        ) : null}
      </section>
    </div>
  );
}

function placeholderFor(kind: string, t: Translate): string {
  switch (kind) {
    case "process":
      return t("rules.ph.process");
    case "ip-cidr":
      return t("rules.ph.ip");
    case "domain":
      return t("rules.ph.domain");
    default:
      return t("rules.ph.suffix");
  }
}
