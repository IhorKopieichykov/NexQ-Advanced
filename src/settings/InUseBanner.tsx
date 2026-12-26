import { Zap } from "lucide-react";

/** The top line of a model tab: what is in use, and what that means. */
export function InUseBanner({ title, note }: { title: string; note: string }) {
  return (
    <div className="flex items-center gap-3 rounded-xl border border-primary/30 bg-primary/5 px-5 py-3.5">
      <Zap className="h-4 w-4 text-primary shrink-0" aria-hidden />
      <div className="flex-1 min-w-0">
        <p className="text-sm font-medium text-foreground">{title}</p>
        <p className="mt-0.5 text-xs text-muted-foreground">{note}</p>
      </div>
    </div>
  );
}
