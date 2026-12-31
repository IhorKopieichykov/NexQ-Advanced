import { FileText, AlertCircle, HelpCircle, FolderOpen, Copy, Check } from "lucide-react";
import { GithubMark } from "../components/icons/GithubMark";
import { NEXQ_VERSION, NEXQ_BUILD_DATE, NEXQ_DEVELOPER } from "../lib/version";
import { useEffect, useState, type ReactNode } from "react";
import { getLogInfo, getRecentLogs, openLogFolder, setVerboseLogging } from "../lib/ipc";
import type { LogInfo } from "../lib/types";
import { persistValue } from "../stores/configStore";
import { showToast } from "../stores/toastStore";
import { open } from "@tauri-apps/plugin-shell";
import { formatDate, useT } from "../i18n";
import { Button, SettingRow, Switch, Tooltip } from "../ui";
import { SettingsSection } from "./SettingsSection";
import { TruncatedText } from "../ui/TruncatedText";
import { hostArch, platformLabel } from "../lib/hostPlatform";

const GITHUB_URL = "https://github.com/naxhq/NexQ";

function formatBuildDate(dateStr: string): string {
  try {
    return formatDate(dateStr, { year: "numeric", month: "short", day: "numeric" });
  } catch {
    return dateStr;
  }
}

/** The app log: where it is, a copy of its end for bug reports, verbose mode. */
function Diagnostics() {
  const t = useT("settings");
  const [info, setInfo] = useState<LogInfo | null>(null);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    getLogInfo().then(setInfo).catch(() => setInfo(null));
  }, []);

  const copyRecent = async () => {
    try {
      await navigator.clipboard.writeText(await getRecentLogs(400));
      setCopied(true);
      setTimeout(() => setCopied(false), 2000);
    } catch (err) {
      showToast(t("about.diagnostics.copyFailed", { error: err instanceof Error ? err.message : String(err) }), "error");
    }
  };

  const toggleVerbose = async () => {
    if (!info) return;
    const verbose = !info.verbose;
    await setVerboseLogging(verbose);
    persistValue("verboseLogging", verbose);
    setInfo({ ...info, verbose });
  };

  const openFolder = () => openLogFolder().catch((err) => showToast(String(err), "error"));

  return (
    <SettingsSection title={t("about.diagnostics.title")} description={t("about.diagnostics.description")}>
      <SettingRow
        label={t("about.diagnostics.folder.label")}
        description={info ? <TruncatedText text={info.file} className="block font-mono text-meta text-muted-foreground/70" /> : undefined}
        help={{ body: t("about.diagnostics.folder.help") }}
      >
        <Button onClick={openFolder} disabled={!info}>
          <FolderOpen className="h-3.5 w-3.5" aria-hidden />
          {t("about.diagnostics.folder.open")}
        </Button>
      </SettingRow>

      <SettingRow label={t("about.diagnostics.copy.label")} help={{ body: t("about.diagnostics.copy.help") }}>
        <Button onClick={copyRecent} disabled={!info}>
          {copied ? <Check className="h-3.5 w-3.5 text-success" aria-hidden /> : <Copy className="h-3.5 w-3.5" aria-hidden />}
          {copied ? t("about.diagnostics.copy.done") : t("about.diagnostics.copy.action")}
        </Button>
      </SettingRow>

      <SettingRow
        label={t("about.diagnostics.verbose.label")}
        description={t("about.diagnostics.verbose.description")}
        help={{ body: t("about.diagnostics.verbose.help"), defaultValue: t("common:off") }}
      >
        <Switch checked={!!info?.verbose} onChange={() => void toggleVerbose()} disabled={!info} aria-label={t("about.diagnostics.verbose.label")} />
      </SettingRow>
    </SettingsSection>
  );
}

function Fact({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="rounded-xl border border-border/30 bg-card/50 p-4">
      <p className="text-meta text-muted-foreground/60">{label}</p>
      <p className="mt-1 text-sm font-medium text-foreground">{children}</p>
    </div>
  );
}

export function AboutSettings() {
  const t = useT("settings");
  const links: Array<{ id: string; icon: ReactNode; url: string }> = [
    { id: "github", icon: <GithubMark className="h-4 w-4 text-muted-foreground" />, url: GITHUB_URL },
    { id: "changelog", icon: <FileText className="h-4 w-4 text-muted-foreground" aria-hidden />, url: `${GITHUB_URL}/blob/main/CHANGELOG.md` },
    { id: "issue", icon: <AlertCircle className="h-4 w-4 text-muted-foreground" aria-hidden />, url: `${GITHUB_URL}/issues/new/choose` },
    { id: "docs", icon: <HelpCircle className="h-4 w-4 text-muted-foreground" aria-hidden />, url: `${GITHUB_URL}/tree/main/docs/user-guide` },
  ];

  return (
    <div className="space-y-6">
      {/* App identity */}
      <div className="rounded-xl border border-border/30 bg-card/50 p-6">
        <div className="flex items-start gap-5">
          <img src="/nexq-icon.png" alt="NexQ" className="h-14 w-14 shrink-0 rounded-2xl" />
          <div>
            <h3 className="text-lg font-bold text-foreground">NexQ</h3>
            <p className="text-xs text-muted-foreground">v{NEXQ_VERSION}</p>
            <p className="mt-2 text-sm text-muted-foreground">{t("about.tagline")}</p>
            <div className="mt-3 flex flex-wrap items-center gap-2">
              {[t("about.chips.tauri"), t("about.chips.stack"), platformLabel()].map((label) => (
                <span key={label} className="inline-flex items-center rounded-full bg-secondary/50 px-3 py-1 text-meta font-medium text-muted-foreground">
                  {label}
                </span>
              ))}
            </div>
          </div>
        </div>
      </div>

      <div className="grid grid-cols-2 gap-3">
        <Fact label={t("about.facts.buildDate")}>{formatBuildDate(NEXQ_BUILD_DATE)}</Fact>
        <Fact label={t("about.facts.developer")}>{NEXQ_DEVELOPER}</Fact>
        <Fact label={t("about.facts.architecture")}>{hostArch() ?? "—"}</Fact>
        <Fact label={t("about.facts.license")}>{t("about.facts.licenseValue")}</Fact>
      </div>

      <Diagnostics />

      {/* Quick links */}
      <div className="grid grid-cols-4 gap-3">
        {links.map(({ id, icon, url }) => (
          <Tooltip key={id} content={t(`about.links.${id}.help`)}>
            <button
              type="button"
              onClick={() => open(url)}
              className="ui-focus flex cursor-pointer flex-col items-center gap-2 rounded-xl border border-border/30 bg-card/50 p-4 transition-colors hover:bg-secondary/30"
            >
              {icon}
              <span className="text-meta font-medium text-muted-foreground">{t(`about.links.${id}.label`)}</span>
            </button>
          </Tooltip>
        ))}
      </div>

      <div className="rounded-xl border border-border/30 bg-card/50 p-5">
        <p className="text-xs leading-relaxed text-muted-foreground/60">{t("about.footer")}</p>
        <Tooltip content={t("about.licenses.help")}>
          <button
            type="button"
            onClick={() => open(`${GITHUB_URL}/blob/main/THIRD_PARTY_NOTICES.md`)}
            className="ui-focus mt-2 cursor-pointer rounded text-xs text-muted-foreground underline underline-offset-2 transition-colors hover:text-foreground"
          >
            {t("about.licenses.label")}
          </button>
        </Tooltip>
      </div>
    </div>
  );
}
