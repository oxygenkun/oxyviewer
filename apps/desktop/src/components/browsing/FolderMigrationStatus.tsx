import { CircleAlert, FolderInput } from "lucide-react";
import { useId, useState } from "react";
import type { FolderMigrationStatus as Migration } from "@/generated/contracts";
import { migrationPhaseLabel } from "@/lib/browse/folderMigration";
import type { MessageKey } from "@/lib/i18n";

export function FolderMigrationStatus({ records, onRestore, t }: {
  records: Migration[];
  onRestore: (record: Migration) => void;
  t: (key: MessageKey) => string;
}) {
  const [expanded, setExpanded] = useState(false);
  const detailId = useId();
  const [record, ...history] = records;
  if (!record) return null;
  const label = t(migrationPhaseLabel[record.phase]);
  const warning = record.phase === "failed" || record.phase === "interrupted";
  const copying = record.phase === "copying" && record.totalBytes > 0;
  const copied = Math.min(record.copiedBytes, record.totalBytes);
  return <span className={"statusbar__notice" + (warning ? " statusbar__notice--error" : "")}>
    <button className="statusbar__notice-toggle" aria-expanded={expanded} aria-controls={expanded ? detailId : undefined}
      onClick={() => setExpanded(!expanded)} title={label}>
      {warning ? <CircleAlert size={12} aria-hidden="true" /> : <FolderInput size={12} aria-hidden="true" />}
      <span role="status">{label}</span>
      {copying ? <span aria-hidden="true">{Math.floor(copied / record.totalBytes * 100)}%</span> : null}
    </button>
    {expanded ? <span id={detailId} className="statusbar__notice-panel is-selectable">
      {copying ? <progress className="statusbar__migration-progress" aria-label={label} max={record.totalBytes} value={copied} /> : null}
      {[record, ...history.filter(item => item.recovery || item.staging)].map(item =>
        <span key={item.id} className="statusbar__migration-entry">
          {item !== record ? <strong>{t(migrationPhaseLabel[item.phase])}</strong> : null}
          <span>{item.source}</span>
          <span>{t("folderMigrationDestination")} · {item.destination}</span>
          {item.staging && !copying ? <span>{t("folderMigrationStaging")} · {item.staging}</span> : null}
          {item.recovery && !copying ? <span>{t("folderMigrationRecovery")} · {item.recovery}</span> : null}
          {item.detail ? <span className="statusbar__notice-detail">{item.detail}</span> : null}
          {item.canRestoreSource ? <button type="button" onClick={() => onRestore(item)}>{t("folderMigrationRestore")}</button> : null}
        </span>)}
    </span> : null}
  </span>;
}
