import { Plus, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { VideoLut, VideoLutState } from "@/generated/contracts";
import { importVideoLut, listVideoLuts, updateVideo } from "@/lib/api";
import type { MessageKey } from "@/lib/i18n";

const messages = {
  load: "videoLutLoad", apply: "videoLutApply", save: "videoLutSave", conflict: "videoLutConflict",
} as const;

interface Props {
  videoId: number;
  lut: VideoLutState;
  close: () => void;
  t: (key: MessageKey) => string;
}

export function VideoLuts({ videoId, lut, close, t }: Props) {
  const [items, setItems] = useState<VideoLut[]>([]);
  const [error, setError] = useState("");
  const [picking, setPicking] = useState(false);
  const [intent, setIntent] = useState<{ id: string | null; until: number }>();
  const current = useRef(true);
  const version = useRef(0);
  const listVersion = useRef(0);
  const sending = useRef(false);
  const queued = useRef<string | null | undefined>(undefined);
  const group = useRef<HTMLDivElement>(null);
  const selected = intent && intent.until > lut.revision ? intent.id : lut.requestedId;
  useEffect(() => {
    current.current = true;
    const request = ++listVersion.current;
    void listVideoLuts().then(list => {
      if (current.current && request === listVersion.current) setItems(list);
    }).catch(reason => {
      if (current.current && request === listVersion.current) setError(String(reason));
    });
    return () => { current.current = false; };
  }, []);
  useEffect(() => {
    const checked = group.current?.querySelector<HTMLInputElement>("input:checked");
    checked?.focus({ preventScroll: true });
    checked?.scrollIntoView?.({ block: "nearest" });
  }, [items]);

  async function choose(id: string | null) {
    version.current++;
    setError("");
    setIntent({ id, until: Infinity });
    queued.current = id;
    if (sending.current) return;
    sending.current = true;
    try {
      while (queued.current !== undefined) {
        const setLut: string | null = queued.current;
        queued.current = undefined;
        try {
          const next = await updateVideo(videoId, { setLut });
          if (current.current && queued.current === undefined) setIntent({ id: setLut, until: next.lut.revision });
        } catch (reason) {
          // A superseded request must not discard the last click, including None.
          if (current.current && queued.current === undefined) {
            setError(String(reason));
            setIntent(undefined);
          }
        }
      }
    } finally {
      sending.current = false;
    }
  }
  async function pick() {
    const before = version.current;
    setPicking(true);
    setError("");
    try {
      const entry = await importVideoLut();
      if (!entry || !current.current) return;
      if (version.current === before) void choose(entry.id);
      listVersion.current++;
      const list = await listVideoLuts();
      if (current.current) setItems(list);
    } catch (reason) {
      if (current.current) setError(String(reason));
    } finally {
      if (current.current) setPicking(false);
    }
  }

  return <div className="video-luts">
    <div className="video-luts__bar">
      <strong>{t("videoLut")}</strong><small>{t("videoLutScope")}</small>
      <button disabled={picking} onClick={pick}><Plus size={14} />{t("videoLutImport")}</button>
      <button className="icon-button" aria-label={t("videoLutClose")} onClick={close}><X size={15} /></button>
    </div>
    <div ref={group} role="radiogroup" aria-label={t("videoLut")} className="video-luts__list">
      {[null, ...items].map(item => {
        const name = item?.fileName ?? "None";
        const id = item?.id ?? null;
        return <label key={id ?? "none"} title={name}>
          <input type="radio" name="video-lut" checked={selected === id} onChange={() => void choose(id)} />
          <span>{name}</span>
        </label>;
      })}
    </div>
    {error ? <div role="alert">{error}</div> : lut.pending || picking ?
      <small role="status">{t("videoLutPending")}</small> : lut.issue &&
      <div role="alert">{t(messages[lut.issue])}
        {lut.issue === "save" && <button onClick={() => void choose(lut.applied?.id ?? null)}>{t("videoRetry")}</button>}
      </div>}
  </div>;
}
