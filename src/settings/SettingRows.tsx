// Rows several settings cards share: a switch and a slider.

import type { ReactNode } from "react";
import { SettingRow, Switch, type HelpContent } from "../ui";

/** One on/off setting with its help. */
export function ToggleRow({
  label,
  description,
  help,
  checked,
  onChange,
}: {
  label: string;
  description?: ReactNode;
  help: HelpContent;
  checked: boolean;
  onChange: (checked: boolean) => void;
}) {
  return (
    <SettingRow label={label} description={description} help={help}>
      <Switch checked={checked} onChange={onChange} aria-label={label} />
    </SettingRow>
  );
}

/** One slider with its label, current value, end labels and help. */
export function SliderRow({
  label,
  description,
  help,
  value,
  display,
  min,
  max,
  step,
  lowLabel,
  highLabel,
  onChange,
}: {
  label: string;
  description?: ReactNode;
  help: HelpContent;
  value: number;
  /** The value as words ("1.5s"): shown beside the slider and read by screen readers. */
  display: string;
  min: number;
  max: number;
  step: number;
  lowLabel?: string;
  highLabel?: string;
  onChange: (value: number) => void;
}) {
  return (
    <SettingRow layout="stacked" label={label} description={description} help={help}>
      {({ controlId, describedBy }) => (
        <div>
          <div className="flex items-center gap-3">
            <input
              id={controlId}
              aria-describedby={describedBy}
              aria-valuetext={display}
              type="range"
              min={min}
              max={max}
              step={step}
              value={value}
              onChange={(e) => onChange(parseFloat(e.target.value))}
              className="h-1.5 flex-1 cursor-pointer appearance-none rounded-full bg-muted accent-primary"
            />
            <span className="min-w-[4rem] text-right text-xs font-mono text-primary tabular-nums">{display}</span>
          </div>
          {(lowLabel || highLabel) && (
            <div className="mt-1.5 flex justify-between text-meta text-muted-foreground/70">
              <span>{lowLabel}</span>
              <span>{highLabel}</span>
            </div>
          )}
        </div>
      )}
    </SettingRow>
  );
}
