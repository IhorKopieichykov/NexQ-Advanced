import { readingTextColor } from "../lib/themeText";
import { useMemo } from "react";
import { useConfigStore } from "../stores/configStore";
import { ColorPickerButton } from "../components/ColorPickerButton";
import { AnswerFeed } from "./AnswerFeed";
import { Tooltip } from "../ui/Tooltip";
import { useT } from "../i18n";

const ALIGN_KEYS = {
  left: { name: "aiResponse.typeset.alignLeft", short: "aiResponse.typeset.alignLeftShort" },
  center: { name: "aiResponse.typeset.alignCenter", short: "aiResponse.typeset.alignCenterShort" },
  right: { name: "aiResponse.typeset.alignRight", short: "aiResponse.typeset.alignRightShort" },
} as const;

/** The assistant's answers: the feed of cards, with the text settings for all of them under it. */
export function AIResponsePanel({ short = false }: { short?: boolean } = {}) {
  const t = useT("overlay");
  const aiResponseFontSize = useConfigStore((s) => s.aiResponseFontSize ?? 12);
  const aiResponseTextColor = useConfigStore((s) => s.aiResponseTextColor ?? "#d4d4d8");
  const aiResponseLineHeight = useConfigStore((s) => s.aiResponseLineHeight ?? 1.6);
  const aiResponseHPad = useConfigStore((s) => s.aiResponseHPad ?? 0);
  const aiResponseAlign = useConfigStore((s) => s.aiResponseAlign ?? "left");
  const setAiResponseFontSize = useConfigStore((s) => s.setAiResponseFontSize);
  const setAiResponseTextColor = useConfigStore((s) => s.setAiResponseTextColor);
  const setAiResponseLineHeight = useConfigStore((s) => s.setAiResponseLineHeight);
  const setAiResponseHPad = useConfigStore((s) => s.setAiResponseHPad);
  const setAiResponseAlign = useConfigStore((s) => s.setAiResponseAlign);

  const proseStyle = useMemo(() => ({
    fontSize: `${aiResponseFontSize}px`,
    color: readingTextColor(aiResponseTextColor),
    lineHeight: aiResponseLineHeight,
    paddingLeft: `${aiResponseHPad}px`,
    paddingRight: `${aiResponseHPad}px`,
    textAlign: aiResponseAlign as React.CSSProperties["textAlign"],
  }), [aiResponseFontSize, aiResponseTextColor, aiResponseLineHeight, aiResponseHPad, aiResponseAlign]);

  return (
    <div className="flex flex-1 min-h-0 flex-col">
      <div className="relative flex-1 min-h-0">
        <AnswerFeed proseStyle={proseStyle} />
      </div>

      {/* Typeset controls */}
      <div className={`flex shrink-0 flex-col gap-1 border-t border-border/10 px-1 pt-1.5 ${short ? "hidden" : ""}`}>
        {/* Row 1: font size + color */}
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          <span className="text-[0.6rem] uppercase tracking-widest text-muted-foreground/40 font-medium">{t("aiResponse.typeset.title")}</span>
          <div className="flex items-center gap-1">
            <Tooltip content={t("aiResponse.typeset.smaller")}>
              <button onClick={() => setAiResponseFontSize(Math.max(8, aiResponseFontSize - 1))} className="h-5 w-5 flex items-center justify-center rounded text-[0.6rem] text-muted-foreground/50 hover:bg-accent/40 hover:text-foreground/70 transition-colors" aria-label={t("aiResponse.typeset.smaller")}>A</button>
            </Tooltip>
            <span className="text-[0.6rem] tabular-nums text-muted-foreground/50 w-6 text-center">{aiResponseFontSize}</span>
            <Tooltip content={t("aiResponse.typeset.larger")}>
              <button onClick={() => setAiResponseFontSize(Math.min(32, aiResponseFontSize + 1))} className="h-5 w-5 flex items-center justify-center rounded text-[0.75rem] font-medium text-muted-foreground/50 hover:bg-accent/40 hover:text-foreground/70 transition-colors" aria-label={t("aiResponse.typeset.larger")}>A</button>
            </Tooltip>
          </div>
          <ColorPickerButton value={aiResponseTextColor} onChange={setAiResponseTextColor} label={t("aiResponse.typeset.color")} />
        </div>
        {/* Row 2: line height + horizontal padding + text align */}
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          {/* Line height */}
          <div className="flex items-center gap-1">
            <span className="text-[0.6rem] text-muted-foreground/40">{t("aiResponse.typeset.lineHeightShort")}</span>
            <Tooltip content={t("aiResponse.typeset.lineHeightLess")}>
              <button onClick={() => setAiResponseLineHeight(Math.max(1.0, parseFloat((aiResponseLineHeight - 0.1).toFixed(1))))} className="h-5 w-5 flex items-center justify-center rounded text-[0.65rem] text-muted-foreground/50 hover:bg-accent/40 hover:text-foreground/70 transition-colors" aria-label={t("aiResponse.typeset.lineHeightLess")}>−</button>
            </Tooltip>
            <span className="text-[0.6rem] tabular-nums text-muted-foreground/50 w-6 text-center">{aiResponseLineHeight.toFixed(1)}</span>
            <Tooltip content={t("aiResponse.typeset.lineHeightMore")}>
              <button onClick={() => setAiResponseLineHeight(Math.min(3.0, parseFloat((aiResponseLineHeight + 0.1).toFixed(1))))} className="h-5 w-5 flex items-center justify-center rounded text-[0.65rem] text-muted-foreground/50 hover:bg-accent/40 hover:text-foreground/70 transition-colors" aria-label={t("aiResponse.typeset.lineHeightMore")}>+</button>
            </Tooltip>
          </div>
          {/* Horizontal padding */}
          <div className="flex items-center gap-1">
            <span className="text-[0.6rem] text-muted-foreground/40">↔</span>
            <Tooltip content={t("aiResponse.typeset.marginLess")}>
              <button onClick={() => setAiResponseHPad(Math.max(0, aiResponseHPad - 4))} className="h-5 w-5 flex items-center justify-center rounded text-[0.65rem] text-muted-foreground/50 hover:bg-accent/40 hover:text-foreground/70 transition-colors" aria-label={t("aiResponse.typeset.marginLess")}>−</button>
            </Tooltip>
            <span className="text-[0.6rem] tabular-nums text-muted-foreground/50 w-6 text-center">{aiResponseHPad}</span>
            <Tooltip content={t("aiResponse.typeset.marginMore")}>
              <button onClick={() => setAiResponseHPad(Math.min(80, aiResponseHPad + 4))} className="h-5 w-5 flex items-center justify-center rounded text-[0.65rem] text-muted-foreground/50 hover:bg-accent/40 hover:text-foreground/70 transition-colors" aria-label={t("aiResponse.typeset.marginMore")}>+</button>
            </Tooltip>
          </div>
          {/* Text align */}
          <div className="flex items-center gap-0.5 rounded border border-border/20 overflow-hidden">
            {(["left", "center", "right"] as const).map((a) => (
              <Tooltip key={a} content={t(ALIGN_KEYS[a].name)}>
                <button
                  onClick={() => setAiResponseAlign(a)}
                  className={`flex h-6 min-w-6 items-center justify-center px-1.5 text-[0.6rem] font-medium transition-colors ui-focus ${aiResponseAlign === a ? "bg-primary/20 text-primary" : "text-muted-foreground/40 hover:text-muted-foreground/70"}`}
                  aria-label={t(ALIGN_KEYS[a].name)}
                >
                  {t(ALIGN_KEYS[a].short)}
                </button>
              </Tooltip>
            ))}
          </div>
        </div>
      </div>
    </div>
  );
}

