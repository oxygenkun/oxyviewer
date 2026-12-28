import { VideoLuts } from "./VideoLuts";
import { ArrowLeft, ChevronDown, Pause, Play, RotateCcw, SkipBack, SkipForward, Volume1, Volume2, VolumeX } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { useWorkspaceStore } from "@/store";
import { closeVideo, updateVideo, type VideoRect } from "@/lib/api";
import type { VideoAction, VideoAudio, VideoSpeed, VideoState } from "@/generated/contracts";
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

function clock(ms: number) {
  const minutes = Math.floor(ms / 60000);
  const pad = (n: number) => String(n).padStart(2, "0");
  const hours = minutes >= 60 ? Math.floor(minutes / 60) + ":" : "";
  return hours + pad(minutes % 60) + ":" + pad(Math.floor(ms / 1000) % 60);
}

function fill(percent: number) {
  return { "--fill": Math.min(100, percent) + "%" } as React.CSSProperties;
}

const CONTROLS_TIMEOUT = 5000;
const CONTROLS_FADE = 200;
const SPEEDS: VideoSpeed[] = ["0.3", "0.5", "0.7", "1", "1.5", "2", "4"];

function useVideoControls(ready: boolean) {
  const autoHide = useWorkspaceStore(state => state.videoControlsAutoHide);
  const [idle, setIdle] = useState(false);
  const timer = useRef<number>(undefined);
  const leavingUntil = useRef(0);
  const pressed = useRef<number>(undefined);
  const keyboardFocus = useRef(false);
  const wake = useCallback(() => {
    window.clearTimeout(timer.current);
    leavingUntil.current = 0;
    setIdle(false);
    if (!autoHide || !ready) return;
    timer.current = window.setTimeout(() => {
      if (pressed.current == null && !keyboardFocus.current) setIdle(true);
    }, CONTROLS_TIMEOUT);
  }, [autoHide, ready]);

  useEffect(() => {
    wake();
    function release(event: PointerEvent | FocusEvent) {
      if (pressed.current == null || ("pointerId" in event && event.pointerId !== pressed.current)) return;
      pressed.current = undefined;
      wake();
    }
    window.addEventListener("pointerup", release, true);
    window.addEventListener("pointercancel", release, true);
    window.addEventListener("blur", release);
    return () => {
      window.removeEventListener("pointerup", release, true);
      window.removeEventListener("pointercancel", release, true);
      window.removeEventListener("blur", release);
      window.clearTimeout(timer.current);
    };
  }, [wake]);

  function leave() {
    if (idle || !ready || !autoHide || pressed.current != null || keyboardFocus.current) return;
    window.clearTimeout(timer.current);
    // Ignore the movement onto the stage that triggered this exit.
    leavingUntil.current = performance.now() + CONTROLS_FADE;
    setIdle(true);
  }

  const visible = !idle || !autoHide || !ready;
  // macOS blends the native video above the WebView. With a binary native
  // cutout, keep the hole until the CSS fade has finished.
  const nativeBlend = navigator.platform.startsWith("Mac");
  const [faded, setFaded] = useState(false);
  useEffect(() => {
    if (visible || nativeBlend) {
      setFaded(false);
      return;
    }
    const delay = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ? 0 : CONTROLS_FADE;
    const finish = window.setTimeout(() => setFaded(true), delay);
    return () => window.clearTimeout(finish);
  }, [visible, nativeBlend]);

  return {
    visible,
    nativeBlend,
    cutout: visible || (!nativeBlend && !faded),
    leave,
    wake,
    onPointerMove() {
      keyboardFocus.current = false;
      if (performance.now() >= leavingUntil.current) wake();
    },
    onPointerDownCapture(event: React.PointerEvent) {
      keyboardFocus.current = false;
      pressed.current = event.pointerId;
      wake();
    },
    onFocusCapture() {
      keyboardFocus.current = pressed.current == null;
      wake();
    },
    onBlurCapture() {
      keyboardFocus.current = false;
      wake();
    },
  };
}

export function VideoLoupe({ videoId, onBack, t, onStep, canGoBack, canGoNext, blocked, onRetry }: VideoLoupeProps) {
  const stage = useRef<HTMLDivElement>(null);
  const toolbar = useRef<HTMLElement>(null);
  const [state, setState] = useState<VideoState>();
  const [error, setError] = useState("");
  const [panel, setPanel] = useState<"luts" | "speed">();
  const lutsOpen = panel === "luts";
  const speedOpen = panel === "speed";
  const speedTrigger = useRef<HTMLButtonElement>(null);
  const [requestedSpeed, setRequestedSpeed] = useState<VideoSpeed>();
  const speed = requestedSpeed ?? state?.speed ?? "1";
  const lutTrigger = useRef<HTMLButtonElement>(null);
  const [drag, setDrag] = useState<number>();
  const gesture = useRef<{ slider: HTMLInputElement; pointerId: number } | null>(null);
  const timeline = useRef({ pending: false });
  const [requestedAudio, setRequestedAudio] = useState<VideoAudio>();
  const audio = requestedAudio ?? state?.audio;
  const volume = audio && !audio.muted ? audio.level : 0;
  const pendingAudio = useRef<VideoAudio | undefined>(undefined);
  const ready = !!state?.width && !error && !blocked;
  const opacity = useWorkspaceStore(state => state.videoControlsOpacity);
  const { visible, nativeBlend, cutout, leave, wake, ...activity } = useVideoControls(ready && !panel);
  const lutName = state?.lut.applied?.fileName ?? "None";
  const closePanel = () => {
    setPanel(undefined);
    (speedOpen ? speedTrigger : lutTrigger).current?.focus();
    wake();
  };
  const failed = useCallback((reason: unknown) => {
    setError(String(reason));
    void closeVideo(videoId).catch(() => {});
  }, [videoId]);
  useLayoutEffect(() => {
    if (error || !stage.current) return;
    const element = stage.current;
    let active = true;
    let timer: number;
    let resized = true;
    const observer = new ResizeObserver(() => { resized = true; });
    observer.observe(element);
    if (toolbar.current) observer.observe(toolbar.current);
    // Only status and occasional layout updates cross the WebView bridge.
    async function refresh() {
      let rect: VideoRect | undefined, controls: VideoRect | undefined;
      if (resized) {
        const { x, y, width, height } = element.getBoundingClientRect();
        // Anchor in window coordinates. WebKit can extend underneath
        // the title bar even when CSS starts below the safe area.
        rect = blocked ? [0, 0, 0, 0] : [x, window.innerHeight - y - height, width, height];
        if (cutout && !blocked && toolbar.current) {
          const bar = toolbar.current.getBoundingClientRect();
          // Only exclude the toolbar from the native child. Never resize the video.
          controls = [bar.x - x, bar.y - y, bar.width, bar.height];
        }
        resized = false;
      }
      try {
        const requested = timeline.current.pending ? null : timeline.current;
        const next = await updateVideo(videoId, undefined, rect, controls, controls ? opacity : undefined);
        if (active) {
          if (requested === timeline.current) setState(next);
          timer = window.setTimeout(refresh, 100);
        }
      } catch (reason) { if (active) failed(reason); }
    }
    void refresh();
    return () => { active = false; observer.disconnect(); window.clearTimeout(timer); };
  }, [videoId, failed, error, blocked, cutout, opacity, panel]);

  const send = (action: VideoAction) => updateVideo(videoId, action).catch(failed);
  // Send the level and mute state together, retaining only the latest drag target.
  const changeVolume = async (value: number) => {
    if (!ready || !audio) return;
    wake();
    const pending = pendingAudio.current;
    const target = { level: value || (pending ?? audio).level, muted: value === 0 };
    setRequestedAudio(target);
    pendingAudio.current = target;
    if (pending) return;
    while (pendingAudio.current) {
      const sent: VideoAudio = pendingAudio.current;
      if (!await send({ audio: sent }) || sent === pendingAudio.current) break;
    }
    pendingAudio.current = undefined;
  };
  const toggleMute = () => {
    const current = pendingAudio.current ?? audio;
    if (current) void changeVolume(current.muted ? current.level : 0);
  };
  const seekTo = async (ms: number) => {
    // A poll started before release may still carry the old position.
    const request = { pending: true };
    timeline.current = request;
    setState(previous => previous && { ...previous, positionMs: ms, ended: false });
    await send({ seek: ms });
    request.pending = false;
  };
  const toggle = async () => {
    if (!ready) return;
    wake();
    if (state.ended) await seekTo(0);
    await send({ pause: !state.ended && !state.paused });
  };
  useEffect(() => {
    function key(event: KeyboardEvent) {
      if (panel && !blocked && !event.isComposing && event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        closePanel();
        return;
      }
      if (blocked || event.isComposing || (event.target instanceof Element && event.target.closest("textarea,select,input:not([type=range]),[contenteditable=true],[role=dialog],[role=menu]"))) return;
      if (event.key === "Escape") onBack();
      else if (event.code === "KeyM" && !event.metaKey && !event.ctrlKey && !event.altKey) {
        if (!event.repeat) void toggleMute();
      }
      else if (event.code === "Space" && !(event.target instanceof HTMLButtonElement)) {
        if (!event.repeat) void toggle();
      } else return;
      event.preventDefault();
      event.stopPropagation();
    }
    // WebKit's native thumb handles dragging. Capturing on the input
    // instead prevents it from tracking movement after pointerdown.
    function cancelDrag() {
      gesture.current = null;
      setDrag(undefined);
    }
    function finish(event: PointerEvent) {
      const active = gesture.current;
      if (!active || active.pointerId !== event.pointerId) return;
      cancelDrag();
      if (event.type === "pointerup") void seekTo(active.slider.valueAsNumber);
    }
    window.addEventListener("keydown", key, true);
    window.addEventListener("blur", cancelDrag);
    window.addEventListener("pointerup", finish, true);
    window.addEventListener("pointercancel", finish, true);
    return () => {
      window.removeEventListener("keydown", key, true);
      window.removeEventListener("blur", cancelDrag);
      window.removeEventListener("pointerup", finish, true);
      window.removeEventListener("pointercancel", finish, true);
    };
  });
  const duration = state?.durationMs ?? 0;
  const position = drag ?? (state?.ended ? duration : state?.positionMs ?? 0);
  const seekMax = Math.max(0, duration - 1);
  const timeLabel = drag == null ? clock(position) : clock(position) + "." + String(position % 1000).padStart(3, "0");
  const toggleLabel = t(state?.ended ? "videoReplay" : !ready || state.paused ? "videoPlay" : "videoPause");
  const muteLabel = t(volume ? "videoMute" : "videoUnmute");
  const Speaker = volume === 0 ? VolumeX : volume < 50 ? Volume1 : Volume2;
  const info = state?.width ? `${state.width} × ${state.height} · ${state.hardware ? "HW" : "SW"}${state.hdr ? " · HDR → SDR" : ""}` : "";
  return <section className="loupe loupe--video" aria-label={t("viewLoupe")} onPointerLeave={leave} {...activity}>
    {!onStep && <header>
      <button className="icon-button" title={t("videoBack")} aria-label={t("videoBack")} onClick={onBack}><ArrowLeft size={18} /></button>
      <strong title={state?.name}>{state?.name}</strong>
    </header>}
    <div className="loupe__stage" ref={stage} data-ready={ready} onClick={panel ? closePanel : toggle}>
      {error ? <span role="alert">{error} {onRetry && <button onClick={onRetry}>{t("videoRetry")}</button>}</span> : !state?.width ? t("videoOpening") : null}
    </div>
    <footer ref={toolbar} data-visible={visible} onPointerLeave={leave}
      style={{
        opacity: visible ? (nativeBlend ? 1 : opacity / 100) : 0,
        transitionDuration: visible ? "0s" : CONTROLS_FADE + "ms",
        // The macOS mask does the fading. Keep its backing controls opaque until it finishes.
        transitionTimingFunction: nativeBlend ? "step-end" : undefined,
      }}>
      {lutsOpen && ready && <VideoLuts videoId={videoId} lut={state.lut} close={closePanel} t={t} />}
      {speedOpen && ready && <div className="video-speeds" role="group" aria-label={t("videoSpeed")}>
        {SPEEDS.map(value => <button key={value} aria-pressed={speed === value} autoFocus={speed === value}
          onClick={() => {
            closePanel();
            if (value === speed) return;
            setRequestedSpeed(value);
            void send({ speed: value });
          }}>{value}×</button>)}
      </div>}
      <input className="video-seek" aria-label={t("videoSeek")} aria-valuetext={timeLabel} type="range" step={1}
        style={fill(seekMax ? 100 * position / seekMax : 0)} disabled={!ready || !duration} max={seekMax}
        value={Math.min(position, seekMax)} onChange={event => {
          const seek = Number(event.currentTarget.value);
          if (!gesture.current) void seekTo(seek);
          else setDrag(seek);
        }} onPointerDown={event => {
          if (event.button !== 0 || gesture.current) return;
          gesture.current = { slider: event.currentTarget, pointerId: event.pointerId };
          setDrag(event.currentTarget.valueAsNumber);
        }} />
      <div className="video-controls">
        <div className="video-timing">
          <div className="video-time" title={info}>
            <time>{timeLabel}<span> / {clock(duration)}</span></time>
            <small>{info}</small>
          </div>
          <button className="video-speed-trigger" ref={speedTrigger} disabled={!ready} aria-expanded={speedOpen}
            title={t("videoSpeed")} aria-label={t("videoSpeed") + " · " + speed + "×"} data-active={speed !== "1"}
            onClick={() => speedOpen ? closePanel() : setPanel("speed")}>{speed}×<ChevronDown size={12} /></button>
        </div>
        <div className="video-transport">
          {onStep && <button className="icon-button" title={t("videoPrevious")} aria-label={t("videoPrevious")}
            disabled={blocked || !canGoBack} onClick={() => onStep(-1)}><SkipBack size={16} /></button>}
          <button className="icon-button video-play" disabled={!ready} title={toggleLabel} aria-label={toggleLabel} onClick={toggle}>
            {state?.ended ? <RotateCcw size={18} /> : !ready || state.paused
              ? <Play size={18} fill="currentColor" /> : <Pause size={18} fill="currentColor" />}
          </button>
          {onStep && <button className="icon-button" title={t("videoNext")} aria-label={t("videoNext")}
            disabled={blocked || !canGoNext} onClick={() => onStep(1)}><SkipForward size={16} /></button>}
        </div>
        <div className="video-audio">
          <button className="video-lut-trigger" aria-expanded={lutsOpen} aria-label={t("videoLut") + " · " + lutName}
            title={lutName} data-active={!!state?.lut.applied} ref={lutTrigger} disabled={!ready}
            onClick={() => lutsOpen ? closePanel() : setPanel("luts")}>LUT · {lutName}{state?.lut.issue ? " !" : ""}</button>
          <button className="icon-button" aria-label={muteLabel} title={muteLabel} disabled={!ready} onClick={toggleMute}>
            <Speaker size={18} />
          </button>
          <input aria-label={t("videoVolume")} aria-valuetext={volume + "%"} type="range"
            style={fill(volume)} value={volume} disabled={!ready}
            onChange={event => void changeVolume(event.currentTarget.valueAsNumber)} />
          <span aria-hidden="true">{volume}%</span>
        </div>
      </div>
    </footer>
  </section>;
}
