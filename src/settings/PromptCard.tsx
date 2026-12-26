import { useState } from "react";
import { Check, ChevronDown, ChevronRight, Edit2, RotateCcw, X } from "lucide-react";
import { useT } from "../i18n";
import { Button, IconButton, SettingRow, Tooltip } from "../ui";

/** One editable prompt: a row with its own edit area. */
export function PromptCard({
  label,
  description,
  help,
  editHelp,
  value,
  canReset,
  isModified,
  onSave,
  onReset,
}: {
  label: string;
  description: string;
  help: string;
  /** What the edit button says, with when a change takes effect. */
  editHelp: string;
  value: string;
  /** There is an original text to go back to. */
  canReset: boolean;
  isModified: boolean;
  onSave: (value: string) => void;
  onReset: () => void;
}) {
  const t = useT("settings");
  const [open, setOpen] = useState(false);
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(value);

  function handleEdit() {
    setDraft(value);
    setEditing(true);
    setOpen(true);
  }

  function handleSave() {
    onSave(draft);
    setEditing(false);
  }

  function handleCancel() {
    setDraft(value);
    setEditing(false);
  }

  function handleReset() {
    onReset();
    setEditing(false);
  }

  const preview = value.length > 120 ? value.slice(0, 120) + "…" : value;

  return (
    <SettingRow
      label={label}
      description={description}
      help={{ body: help }}
      layout="stacked"
    >
      {({ controlId }) => (
        <div>
          <div className="flex items-center justify-between gap-2">
            <span className="min-w-0">
              {isModified && (
                <span className="rounded border border-warning/30 bg-warning/10 px-1.5 py-0.5 text-meta font-medium text-warning">{t("scenarios.modified")}</span>
              )}
            </span>
            <span className="flex shrink-0 items-center gap-1">
              {isModified && canReset && (
                <Tooltip content={t("scenarios.prompts.resetHelp")}>
                  <IconButton aria-label={t("scenarios.prompts.resetAria", { prompt: label })} onClick={handleReset}>
                    <RotateCcw className="h-3.5 w-3.5" aria-hidden />
                  </IconButton>
                </Tooltip>
              )}
              <Tooltip content={editHelp}>
                <IconButton aria-label={t("scenarios.prompts.editAria", { prompt: label })} onClick={handleEdit}>
                  <Edit2 className="h-3.5 w-3.5" aria-hidden />
                </IconButton>
              </Tooltip>
              <Tooltip content={open ? t("scenarios.prompts.hideHelp") : t("scenarios.prompts.showHelp")}>
                <IconButton
                  aria-label={open ? t("scenarios.prompts.hideAria", { prompt: label }) : t("scenarios.prompts.showAria", { prompt: label })}
                  aria-expanded={open}
                  onClick={() => !editing && setOpen((o) => !o)}
                >
                  {open ? <ChevronDown className="h-3.5 w-3.5" aria-hidden /> : <ChevronRight className="h-3.5 w-3.5" aria-hidden />}
                </IconButton>
              </Tooltip>
            </span>
          </div>

          {open && (
            <div className="mt-2 rounded-lg border border-border/20 bg-background/40 px-3 py-2.5">
              {editing ? (
                <div className="flex flex-col gap-2">
                  <textarea
                    id={controlId}
                    value={draft}
                    onChange={(e) => setDraft(e.target.value)}
                    rows={8}
                    className="w-full resize-y rounded-lg border border-border/40 bg-background/60 px-3 py-2.5 font-mono text-xs leading-relaxed text-foreground placeholder-muted-foreground focus:border-primary focus:outline-none focus:ring-1 focus:ring-primary/20"
                    autoFocus
                  />
                  <div className="flex items-center justify-end gap-2">
                    <Button size="sm" onClick={handleCancel}>
                      <X className="h-3 w-3" aria-hidden />
                      {t("scenarios.cancel")}
                    </Button>
                    <Button size="sm" variant="primary" onClick={handleSave}>
                      <Check className="h-3 w-3" aria-hidden />
                      {t("scenarios.save")}
                    </Button>
                  </div>
                </div>
              ) : (
                <pre className="whitespace-pre-wrap font-mono text-xs leading-relaxed text-muted-foreground/80">{preview}</pre>
              )}
            </div>
          )}
        </div>
      )}
    </SettingRow>
  );
}
