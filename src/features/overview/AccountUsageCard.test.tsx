// @vitest-environment jsdom
import React from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import AccountUsageCard from "./AccountUsageCard";
import Usage from "../Usage";
import { put, queryClient } from "../../lib/store";
import type { TokenSummary } from "../../lib/api";
import type { UsageOverview } from "../../lib/generated/UsageOverview";

const mock = vi.hoisted(() => ({ call: vi.fn() }));
vi.mock("../../lib/ipc", () => ({ call: mock.call }));

function deferred<T>() {
  let resolve!: (v: T) => void;
  const promise = new Promise<T>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}

function setVisibility(state: DocumentVisibilityState) {
  Object.defineProperty(document, "visibilityState", {
    configurable: true,
    value: state,
  });
  document.dispatchEvent(new Event("visibilitychange"));
}

const sampleSummary = (messages: number): TokenSummary => ({
  days: 1,
  input: 1000,
  output: 200,
  cache_write: 0,
  cache_write_1h: 0,
  cache_read: 4000,
  messages,
  hit_rate: 0.8,
  saved_usd: 0.02,
  unpriced_models: 0,
  unattributed: 0,
  unattributed_messages: 0,
  priced_from_snapshot: false,
  daily: [],
  cost_usd: 0.5,
  cost_parts: { input: 0.1, output: 0.2, cache_write: 0, cache_read: 0.2 },
  spend: {
    today: { usd: 0.5, messages, unpriced_messages: 0 },
    last_7d: { usd: 1.5, messages, unpriced_messages: 0 },
    last_30d: { usd: 3.0, messages, unpriced_messages: 0 },
  },
  models: [],
  hourly: [],
  recent: [],
  empty_replies: 0,
  last_at: null,
  unpriced: [],
  prices_used: [],
  coverage: {
    sessions: 1,
    files_read: 1,
    files_failed: 0,
    duplicates: 0,
    undated: 0,
  },
});

const activeAccounts = {
  slots: [
    {
      label: "main",
      active: true,
      logged_in: true,
      cli_days_left: 10,
      account_uuid: "0000aaaa-1111-4222-8333-444455556666",
      email: "user@example.com",
      org_name: null,
      expires_at: null,
      dir: "C:\\slot\\main",
      desktop_dir: null,
      plan: "Claude Pro",
      billing: null,
      plan_fetched_at: null,
      desktop_profile: false,
      usage: null,
      login_problem: null,
    },
  ],
  desktop: { managed: false, active: null },
};

function wrap(ui: React.ReactNode, route = "/") {
  return (
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={[route]}>{ui}</MemoryRouter>
    </QueryClientProvider>
  );
}

beforeEach(() => {
  vi.useFakeTimers();
  setVisibility("visible");
  mock.call.mockReset();
  queryClient.clear();
  put("accounts", activeAccounts);
  put("codexAccounts", { slots: [] });
  put("antigravity", {
    accounts: { slots: [] },
    identity: null,
    identity_error: null,
  });
});

afterEach(() => {
  cleanup();
  queryClient.clear();
  setVisibility("visible");
  vi.useRealTimers();
});

describe("用量轮询防重叠与后台停表", () => {
  it("概览页 AccountUsageCard：上一轮未完成时不发第二轮且按钮禁用，页面隐藏时不轮询", async () => {
    const first = deferred<TokenSummary>();
    const second = deferred<TokenSummary>();
    const third = deferred<TokenSummary>();
    let n = 0;
    mock.call.mockImplementation((cmd: string) => {
      if (cmd === "accounts_token_summary") {
        n += 1;
        if (n === 1) return first.promise;
        if (n === 2) return second.promise;
        return third.promise;
      }
      if (cmd === "accounts_list") return Promise.resolve(activeAccounts);
      return Promise.resolve(null);
    });

    render(wrap(<AccountUsageCard />));

    const summaryCalls = () =>
      mock.call.mock.calls.filter(([c]) => c === "accounts_token_summary")
        .length;

    expect(summaryCalls()).toBe(1);
    const refreshBtn = screen.getByRole("button", { name: "立刻重算用量" });
    expect((refreshBtn as HTMLButtonElement).disabled).toBe(true);

    // 第一轮悬而未决，过了 3 分钟也不得再发第二轮。
    await act(async () => {
      vi.advanceTimersByTime(180_000);
    });
    expect(summaryCalls()).toBe(1);

    // 第一轮返回后按钮恢复，下一分钟定时正常发出第二轮。
    await act(async () => {
      first.resolve(sampleSummary(5));
      await Promise.resolve();
    });
    expect((refreshBtn as HTMLButtonElement).disabled).toBe(false);

    await act(async () => {
      vi.advanceTimersByTime(60_000);
    });
    expect(summaryCalls()).toBe(2);

    await act(async () => {
      second.resolve(sampleSummary(8));
      await Promise.resolve();
    });

    // 页面隐藏（缩到托盘）：过 5 分钟零调用；回到前台立刻读一次。
    await act(async () => {
      setVisibility("hidden");
      vi.advanceTimersByTime(300_000);
      await Promise.resolve();
    });
    expect(summaryCalls()).toBe(2);

    await act(async () => {
      setVisibility("visible");
      await Promise.resolve();
    });
    expect(summaryCalls()).toBe(3);

    await act(async () => {
      third.resolve(sampleSummary(9));
      await Promise.resolve();
    });
  });

  it("用量明细页 Usage：上一轮未完成时不重叠，页面隐藏时停止轮询并在回到前台时立刻读一次", async () => {
    const first = deferred<UsageOverview>();
    const second = deferred<UsageOverview>();
    let n = 0;
    mock.call.mockImplementation((cmd: string) => {
      if (cmd === "accounts_usage_overview") {
        n += 1;
        return n === 1 ? first.promise : second.promise;
      }
      if (cmd === "accounts_list") return Promise.resolve(activeAccounts);
      if (cmd === "antigravity_status") {
        return Promise.resolve({
          accounts: { slots: [] },
          identity: null,
          identity_error: null,
        });
      }
      return Promise.resolve({ slots: [] });
    });

    render(wrap(<Usage />, "/usage?side=claude"));

    const overviewCalls = () =>
      mock.call.mock.calls.filter(([c]) => c === "accounts_usage_overview")
        .length;

    expect(overviewCalls()).toBe(1);
    const refreshBtn = screen.getByRole("button", { name: "重新统计" });
    expect((refreshBtn as HTMLButtonElement).disabled).toBe(true);

    // 上一轮未回来，经过两轮 60s 定时器都不发新请求。
    await act(async () => {
      vi.advanceTimersByTime(120_000);
    });
    expect(overviewCalls()).toBe(1);

    await act(async () => {
      first.resolve({ summary: sampleSummary(3), by_account: [] });
      await Promise.resolve();
    });
    expect((refreshBtn as HTMLButtonElement).disabled).toBe(false);

    // 页面隐藏后过 5 分钟不再轮询。
    await act(async () => {
      setVisibility("hidden");
      vi.advanceTimersByTime(300_000);
      await Promise.resolve();
    });
    expect(overviewCalls()).toBe(1);

    // 回到前台立刻读一次。
    await act(async () => {
      setVisibility("visible");
      await Promise.resolve();
    });
    expect(overviewCalls()).toBe(2);

    await act(async () => {
      second.resolve({ summary: sampleSummary(4), by_account: [] });
      await Promise.resolve();
    });
  });
});
