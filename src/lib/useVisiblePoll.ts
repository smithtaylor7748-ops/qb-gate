import { useCallback, useEffect, useRef, useState } from "react";

export interface VisiblePollOptions<T> {
  /** false 时停表并清空状态，不发请求（例如没有激活槽位）。 */
  enabled: boolean;
  /** 前台可见时的轮询间隔（毫秒）。 */
  intervalMs: number;
  /** 决定何时开启新一轮（例如槽位、时间档或页签变化）；旧轮次的在途响应会被丢弃。 */
  key: string;
  /** 实际取数函数。 */
  fetcher: () => Promise<T>;
  /** 切 key 时是否先清空旧 data。默认 true；用量明细页需要保留旧数淡出时传 false。 */
  clearOnKeyChange?: boolean;
}

export interface VisiblePollResult<T> {
  data: T | null;
  error: string;
  busy: boolean;
  /** 手动重算：同一轮已有在途请求时直接复用那一轮，不另发重叠请求。 */
  refresh: () => Promise<void>;
}

/**
 * 前台可见时按固定间隔轮询，同时守住三条：
 *
 * 1. 上一轮没回来就不发下一轮（防重叠；手动重算也合并到在途请求）；
 * 2. 页面隐藏（最小化或缩到托盘，`document.visibilityState === "hidden"`）时停止轮询；
 * 3. 回到前台立刻读一次，再接着按间隔轮询。
 */
export function useVisiblePoll<T>({
  enabled,
  intervalMs,
  key,
  fetcher,
  clearOnKeyChange = true,
}: VisiblePollOptions<T>): VisiblePollResult<T> {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  const fetcherRef = useRef(fetcher);
  fetcherRef.current = fetcher;

  const epochRef = useRef(0);
  const manualRunRef = useRef<(() => Promise<void>) | null>(null);

  useEffect(() => {
    const epoch = ++epochRef.current;
    let inFlight: Promise<void> | null = null;
    let timer: number | null = null;

    if (!enabled) {
      manualRunRef.current = null;
      setData(null);
      setError("");
      setBusy(false);
      return;
    }

    if (clearOnKeyChange) {
      setData(null);
    }
    setError("");

    const run = (): Promise<void> => {
      if (epochRef.current !== epoch) return Promise.resolve();
      if (inFlight) return inFlight;
      setBusy(true);
      setError("");
      let p: Promise<void> | null = null;
      p = (async () => {
        try {
          const next = await fetcherRef.current();
          if (epochRef.current === epoch) {
            setData(next);
            setError("");
          }
        } catch (e) {
          if (epochRef.current === epoch) {
            setError(e instanceof Error ? e.message : String(e));
          }
        } finally {
          if (inFlight === p) inFlight = null;
          if (epochRef.current === epoch) setBusy(false);
        }
      })();
      inFlight = p;
      return p;
    };

    manualRunRef.current = run;

    const stopTimer = () => {
      if (timer !== null) {
        window.clearInterval(timer);
        timer = null;
      }
    };

    const startTimer = () => {
      stopTimer();
      timer = window.setInterval(() => {
        if (document.visibilityState === "hidden") return;
        void run();
      }, intervalMs);
    };

    const onVisibilityChange = () => {
      if (document.visibilityState === "hidden") {
        stopTimer();
      } else {
        void run();
        startTimer();
      }
    };

    document.addEventListener("visibilitychange", onVisibilityChange);

    if (document.visibilityState !== "hidden") {
      void run();
      startTimer();
    }

    return () => {
      if (epochRef.current === epoch) {
        epochRef.current += 1;
      }
      if (manualRunRef.current === run) {
        manualRunRef.current = null;
      }
      stopTimer();
      document.removeEventListener("visibilitychange", onVisibilityChange);
    };
  }, [enabled, key, intervalMs, clearOnKeyChange]);

  const refresh = useCallback(() => {
    return manualRunRef.current ? manualRunRef.current() : Promise.resolve();
  }, []);

  return { data, error, busy, refresh };
}
