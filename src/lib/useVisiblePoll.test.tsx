// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import { useVisiblePoll } from "./useVisiblePoll";

function deferred<T>() {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function setVisibility(state: DocumentVisibilityState) {
  Object.defineProperty(document, "visibilityState", {
    configurable: true,
    value: state,
  });
  document.dispatchEvent(new Event("visibilitychange"));
}

beforeEach(() => {
  vi.useFakeTimers();
  setVisibility("visible");
});

afterEach(() => {
  cleanup();
  setVisibility("visible");
  vi.useRealTimers();
});

describe("useVisiblePoll", () => {
  it("上一轮没完成时不发第二轮，完成后下一轮正常推进", async () => {
    const first = deferred<number>();
    const second = deferred<number>();
    const fetcher = vi
      .fn<() => Promise<number>>()
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise);

    const { result } = renderHook(() =>
      useVisiblePoll({
        enabled: true,
        intervalMs: 60_000,
        key: "main:1",
        fetcher,
      }),
    );

    expect(fetcher).toHaveBeenCalledTimes(1);
    expect(result.current.busy).toBe(true);

    // 连续过了三个轮询周期，第一轮还没回来：绝不重叠发第二轮。
    await act(async () => {
      vi.advanceTimersByTime(180_000);
    });
    expect(fetcher).toHaveBeenCalledTimes(1);

    // 手动 refresh 也合并到正在进行的那一轮，不另发请求。
    await act(async () => {
      void result.current.refresh();
    });
    expect(fetcher).toHaveBeenCalledTimes(1);

    // 第一轮返回后，busy 清零；再过一个周期才发第二轮。
    await act(async () => {
      first.resolve(42);
      await Promise.resolve();
    });
    expect(result.current.busy).toBe(false);
    expect(result.current.data).toBe(42);

    await act(async () => {
      vi.advanceTimersByTime(60_000);
    });
    expect(fetcher).toHaveBeenCalledTimes(2);

    await act(async () => {
      second.resolve(99);
      await Promise.resolve();
    });
    expect(result.current.data).toBe(99);
  });

  it("页面隐藏时停止轮询，回到前台立刻读一次并恢复定时", async () => {
    let n = 0;
    const fetcher = vi.fn(async () => ++n);

    const { result } = renderHook(() =>
      useVisiblePoll({
        enabled: true,
        intervalMs: 60_000,
        key: "main:1",
        fetcher,
      }),
    );

    await act(async () => {
      await Promise.resolve();
    });
    expect(fetcher).toHaveBeenCalledTimes(1);
    expect(result.current.data).toBe(1);

    // 面板最小化或缩到托盘：停表，过 10 分钟也不发一次。
    await act(async () => {
      setVisibility("hidden");
      vi.advanceTimersByTime(600_000);
      await Promise.resolve();
    });
    expect(fetcher).toHaveBeenCalledTimes(1);

    // 回到前台：立刻读一次，之后重新按 60 秒轮询。
    await act(async () => {
      setVisibility("visible");
      await Promise.resolve();
    });
    expect(fetcher).toHaveBeenCalledTimes(2);
    expect(result.current.data).toBe(2);

    await act(async () => {
      vi.advanceTimersByTime(60_000);
      await Promise.resolve();
    });
    expect(fetcher).toHaveBeenCalledTimes(3);
  });

  it("挂起期间旧请求仍在途时回到前台，合并到在途请求不重叠", async () => {
    const first = deferred<number>();
    const fetcher = vi
      .fn<() => Promise<number>>()
      .mockReturnValueOnce(first.promise);

    renderHook(() =>
      useVisiblePoll({
        enabled: true,
        intervalMs: 60_000,
        key: "main:1",
        fetcher,
      }),
    );
    expect(fetcher).toHaveBeenCalledTimes(1);

    await act(async () => {
      setVisibility("hidden");
      vi.advanceTimersByTime(120_000);
      setVisibility("visible");
      await Promise.resolve();
    });
    expect(fetcher).toHaveBeenCalledTimes(1);
  });

  it("切 key 时丢弃旧轮次的迟到响应，不盖掉新结果", async () => {
    const slowOld = deferred<string>();
    const fastNew = deferred<string>();
    const fetcher = vi
      .fn<() => Promise<string>>()
      .mockReturnValueOnce(slowOld.promise)
      .mockReturnValueOnce(fastNew.promise);

    const { result, rerender } = renderHook(
      ({ key }) =>
        useVisiblePoll({
          enabled: true,
          intervalMs: 60_000,
          key,
          fetcher,
          clearOnKeyChange: false,
        }),
      { initialProps: { key: "claude:30" } },
    );

    rerender({ key: "claude:7" });

    await act(async () => {
      fastNew.resolve("7天结果");
      await Promise.resolve();
    });
    expect(result.current.data).toBe("7天结果");

    await act(async () => {
      slowOld.resolve("30天旧结果");
      await Promise.resolve();
    });
    expect(result.current.data).toBe("7天结果");
  });
});
