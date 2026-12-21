import { ChevronLeft, ChevronRight, ArrowLeft, Pause, Play, RotateCcw, Volume2, VolumeX } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { closeVideo, updateVideo } from "@/lib/api";
import type { VideoAction, VideoState } from "@/generated/contracts";
import type { MessageKey } from "@/lib/i18n";

export interface VideoLoupeProps {
  videoId: number;
  onStep?: (direction: -1 | 1) => void;
  canGoBack?: boolean;
  canGoNext?: boolean;
  blocked?: boolean;
  onRetry?: () => void;
  onBack: () => void;
  t: (key: MessageKey) => string;
}

const clock = (ms: number) => [Math.floor(ms / 60000), Math.floor(ms / 1000) % 60]
  .map(n => String(n).padStart(2, "0")).join(":");

export function VideoLoupe({ videoId, onBack, t, onStep, canGoBack, canGoNext, blocked, onRetry }: VideoLoupeProps) {
  const stage = useRef<HTMLDivElement>(null);
  const [state, setState] = useState<VideoState>();
  const [error, setError] = useState("");
  const [drag, setDrag] = useState<number>();
  const [volume, setVolume] = useState(100);
  const failed = useCallback((reason: unknown) => {
    setError(String(reason));
    void closeVideo(videoId).catch(() => {});
  }, [videoId]);
  useEffect(() => {
    if (error || !stage.current) return;
    const element = stage.current;
    let active = true;
    let timer: number;
    let resized = true;
    const observer = new ResizeObserver(() => { resized = true; });
    observer.observe(element);
    // Only status and occasional layout updates cross the WebView bridge.
    async function refresh() {
      let rect;
      if (resized) {
        const { x, y, width, height } = element.getBoundingClientRect();
        // Anchor in window coordinates. WebKit can extend underneath
        // the title bar even when CSS starts below the safe area.
        rect = blocked ? [0, 0, 0, 0] : [x, window.innerHeight - y - height, width, height];
        resized = false;
      }
      try {
        const next = await updateVideo(videoId, undefined, rect);
        if (active) {
          setState(next);
          timer = window.setTimeout(refresh, 100);
        }
      } catch (reason) { if (active) failed(reason); }
    }
    void refresh();
    return () => { active = false; observer.disconnect(); window.clearTimeout(timer); };
  }, [videoId, failed, error, blocked]);

  const send = (action: VideoAction) => updateVideo(videoId, action).catch(failed);
  const toggle = async () => {
    if (!state) return;
    if (state.ended) await send({ seek: 0 });
    await send({ pause: !state.ended && !state.paused });
  };
  useEffect(() => {
    function key(event: KeyboardEvent) {
      if (blocked || event.isComposing || (event.target instanceof Element && event.target.closest("textarea,select,input:not([type=range]),[contenteditable=true],[role=dialog],[role=menu]"))) return;
      if (event.key === "Escape") onBack();
      else if (event.code === "KeyM" && !event.metaKey && !event.ctrlKey && !event.altKey) {
        if (!event.repeat && state) void send({ mute: !state.muted });
      }
      else if (event.code === "Space" && !(event.target instanceof HTMLButtonElement)) {
        if (!event.repeat) void toggle();
      } else return;
      event.preventDefault();
      event.stopPropagation();
    }
    window.addEventListener("keydown", key, true);
    return () => window.removeEventListener("keydown", key, true);
  });
  const duration = state?.durationMs ?? 0;
  const position = drag ?? (state?.ended ? duration : state?.positionMs ?? 0);
  const toggleLabel = t(state?.ended ? "videoReplay" : state?.paused ? "videoPlay" : "videoPause");
  const muteLabel = t(state?.muted ? "videoUnmute" : "videoMute");
  return <section className="loupe loupe--video" aria-label={t("viewLoupe")}>
    <header>
      <button className="icon-button" title={t("videoBack")} aria-label={t("videoBack")} onClick={onBack}><ArrowLeft size={18} /></button>
      {onStep && <>
        <button className="icon-button" title={t("videoPrevious")} aria-label={t("videoPrevious")} disabled={!canGoBack} onClick={() => onStep(-1)}><ChevronLeft size={17} /></button>
        <button className="icon-button" title={t("videoNext")} aria-label={t("videoNext")} disabled={!canGoNext} onClick={() => onStep(1)}><ChevronRight size={17} /></button>
      </>}
      <strong title={state?.name}>{state?.name}</strong>
      {!!state?.width && <span>{state.width} × {state.height} · {state.hardware ? "HW" : "SW"}{state.hdr && " · HDR → SDR"}</span>}
    </header>
    <div className="loupe__stage" ref={stage} onClick={() => { if (state?.width && !error) void toggle(); }}>
      {error ? <span role="alert">{error} {onRetry && <button onClick={onRetry}>{t("videoRetry")}</button>}</span> : !state?.width ? t("videoOpening") : null}
    </div>
    <footer>
      <button className="icon-button" disabled={!state?.width || !!error} title={toggleLabel} aria-label={toggleLabel} onClick={toggle}>
        {state?.ended ? <RotateCcw size={17} /> : state?.paused ? <Play size={17} /> : <Pause size={17} />}
      </button>
      <time>{clock(position)} / {clock(duration)}</time>
      <input aria-label={t("videoSeek")} type="range" disabled={!duration || !!error} max={Math.max(0, duration - 1)}
        value={position} onChange={event => {
          const seek = Number(event.currentTarget.value);
          if (drag == null) void send({ seek });
          else setDrag(seek);
        }} onPointerDown={event => { event.currentTarget.setPointerCapture(event.pointerId); setDrag(position); }}
        onPointerUp={event => { setDrag(undefined); void send({ seek: Number(event.currentTarget.value) }); }}
        onPointerCancel={() => setDrag(undefined)} />
      <button className="icon-button" aria-label={muteLabel} title={muteLabel} disabled={!state?.width || !!error}
        onClick={() => void send({ mute: !state?.muted })}>{state?.muted ? <VolumeX size={17} /> : <Volume2 size={17} />}</button>
      <input aria-label={t("videoVolume")} type="range" value={volume} disabled={!!error}
        onChange={event => { const value = Number(event.currentTarget.value); setVolume(value); void send({ volume: value }); }} />
    </footer>
  </section>;
}
