import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import fixture from "./fixtures/state.json";
import type { AppState, SandboxCost, UsageCost, UsageView } from "./types";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...a: unknown[]) => invoke(...a), isTauri: () => true }));
vi.mock("./hero/HeroCube", () => ({ HeroCube: () => null }));
let emit: (s: AppState) => void = () => {};
vi.mock("@tauri-apps/api/event", () => ({
  listen: (name: string, cb: (e: { payload: unknown }) => void) => {
    if (name === "state") emit = (s) => cb({ payload: s });
    return Promise.resolve(() => {});
  },
}));

import App from "./App";
import { runTime } from "./Usage";

const base = {
  ...(fixture as unknown as AppState),
  signedIn: true,
  starting: false,
  progress: null,
  error: null,
  orgs: [
    { id: "org-team", name: "Team", tier: "pro", personal: false },
    { id: "org-me", name: "Me", tier: "free", personal: true },
  ],
  orgId: "org-team",
  tier: "pro",
} as AppState;

const cost: UsageCost = {
  monthStart: "2026-12-01T00:00:00Z",
  ratedUntil: "2026-12-24T09:00:00Z",
  total: 13.86,
  included: 20,
  over: 0,
  compute: 8.51,
  gpu: 4.59,
  mac: 0,
  disk: 0.62,
  traffic: 0.14,
  other: 0.001,
  credits: 0,
  creditsExpire: null,
  freeHours: 0,
};
const row = (id: string, over: Partial<SandboxCost> = {}): SandboxCost => ({ id, name: id, usd: 1, runningSeconds: 7200, deleted: false, ...over });
const usage: UsageView = {
  orgId: "org-team",
  cost,
  sandboxes: { used: 3, max: null },
  snapshots: { used: 4, max: 10 },
  disk: { used: 140, max: 1024 },
  bySandbox: [row("dev-1"), row("sb-9", { name: null, usd: 0.004, deleted: true }), row("idle", { usd: 0, runningSeconds: 0 })],
  more: 0,
};

let answer: (orgId: string) => Promise<UsageView>;
const reads = () =>
  invoke.mock.calls.filter(([c]) => c === "get_usage").map(([, a]) => {
    expect(a.account).toBe(base.accountId);
    return a.orgId;
  });

async function open(state: AppState = base) {
  invoke.mockImplementation((cmd: string, args: { orgId: string }) => {
    if (cmd === "get_state") return Promise.resolve(state);
    if (cmd === "usage_accounts") return Promise.resolve([[state.accounts[0], state.orgs],
      [{id: "work",login:"beth",status:"signedIn",attention:false}, [{id:"org-b",name:"Studio",tier:"pro",personal:false}]]]);
    if (cmd === "get_usage") return answer(args.orgId);
    return Promise.resolve(cmd === "agent_status" ? false : undefined);
  });
  render(<App />);
  const button = await screen.findByRole("button", { name: /^Usage of / });
  expect(reads()).toEqual([]);
  await userEvent.click(button);
}

beforeEach(() => {
  answer = () => Promise.resolve(usage);
});
afterEach(() => {
  cleanup();
  invoke.mockReset();
  localStorage.clear();
});

test("the screen shows what the selected workspace used this month", async () => {
  await open();
  const month = await screen.findByRole("region", { name: "This month" });
  expect(reads()).toEqual(["org-team"]);
  expect(screen.getByText("Team")).toBeTruthy();
  expect(within(month).getByRole("heading", { name: "December 2026" })).toBeTruthy();
  expect(within(month).getByRole("meter").getAttribute("aria-valuetext")).toBe("$13.86 of $20.00");
  for (const [part, usd] of [["Compute", "$8.51"], ["GPU", "$4.59"], ["Disk", "$0.62"], ["Traffic", "$0.14"]]) {
    expect(within(month).getByText(part).parentElement?.textContent).toContain(usd);
  }
  // A part that cost nothing, or next to nothing, has no row.
  for (const part of ["Mac", "Other", "Over the included amount", "Credits"]) expect(within(month).queryByText(part)).toBeNull();

  const now = screen.getByRole("region", { name: "In use now" });
  expect(within(now).getByText("Sandboxes").parentElement?.textContent).toBe("Sandboxes3");
  expect(within(now).getByText("Snapshots").parentElement?.textContent).toContain("4 of 10");
  expect(within(now).getByText("Disk").parentElement?.textContent).toContain("140 of 1,024 GB");

  const rows = within(screen.getByRole("list", { name: "Sandboxes this month" })).getAllByRole("listitem");
  expect(rows.map((r) => r.textContent)).toEqual(["dev-12 h$1.00", "sb-92 h · Deleted< $0.01"]);
});

test("a month over the included amount says by how much", async () => {
  answer = () => Promise.resolve({ ...usage, cost: { ...cost, total: 27.4, over: 7.4, credits: 5, creditsExpire: "2027-01-15T12:00:00Z" } });
  await open();
  const month = await screen.findByRole("region", { name: "This month" });
  expect(within(month).getByText("Over the included amount").parentElement?.textContent).toContain("$7.40");
  expect(within(month).getByText("Credits, until Jan 15").parentElement?.textContent).toContain("$5.00");
  expect(within(month).getByRole("meter").getAttribute("aria-valuenow")).toBe("20");
});

test("a free workspace shows running time and no amounts", async () => {
  answer = () => Promise.resolve({ ...usage, orgId: "org-me", cost: { ...cost, total: 0, included: 0, compute: 0, gpu: 0, disk: 0, traffic: 0, freeHours: 61.5 } });
  await open({ ...base, orgId: "org-me", tier: "free" });
  const month = await screen.findByRole("region", { name: "This month" });
  expect(reads()).toEqual(["org-me"]);
  expect(within(month).getByText("Cost").parentElement?.textContent).toContain("Free");
  expect(within(month).getByText("Running time").parentElement?.textContent).toContain("62 h");
  expect(document.querySelector(".usage-view")?.textContent).not.toContain("$");
});

test("a failed read shows its reason here, and Try again reads once more", async () => {
  answer = () => Promise.reject({ kind: "network", message: "Can't reach instabox.", action: "retry" });
  await open();
  expect((await screen.findByRole("alert")).textContent).toContain("Can't reach instabox.");
  answer = () => Promise.resolve(usage);
  await userEvent.click(screen.getByRole("button", { name: "Try again" }));
  expect(await screen.findByText("$13.86")).toBeTruthy();
  expect(screen.queryByRole("alert")).toBeNull();
  expect(reads()).toHaveLength(2);
});

test("a failed refresh keeps the numbers that are there", async () => {
  await open();
  await screen.findByText("$13.86");
  answer = () => Promise.reject({ kind: "network", message: "Can't reach instabox.", action: "retry" });
  await userEvent.click(screen.getByRole("button", { name: "Refresh" }));
  expect(await screen.findByRole("alert")).toBeTruthy();
  expect(screen.getByText("$13.86")).toBeTruthy();
});

test("a state update reads nothing, and another workspace never shows the numbers of the last one", async () => {
  const late: ((u: UsageView) => void)[] = [];
  answer = () => new Promise((done) => late.push(done));
  await open();
  await waitFor(() => expect(late).toHaveLength(1));
  act(() => emit({ ...base, seq: base.seq + 1 }));
  expect(reads()).toEqual(["org-team"]);
  act(() => emit({ ...base, seq: base.seq + 2, orgId: "org-me", tier: "free" }));
  await waitFor(() => expect(reads()).toEqual(["org-team", "org-me"]));
  await act(async () => late[0](usage));
  expect(screen.queryByText("$13.86")).toBeNull();
  expect(screen.getByText("Loading the usage…")).toBeTruthy();
});

test("a long list opens in full, and names what the server left out", async () => {
  answer = () => Promise.resolve({ ...usage, bySandbox: Array.from({ length: 8 }, (_, i) => row(`box-${i}`)), more: 1200 });
  await open();
  const list = await screen.findByRole("list", { name: "Sandboxes this month" });
  expect(within(list).getAllByRole("listitem")).toHaveLength(5);
  await userEvent.click(screen.getByRole("button", { name: "Show all 8" }));
  expect(within(list).getAllByRole("listitem")).toHaveLength(8);
  expect(screen.getByText("And 1,200 more that used less compute.")).toBeTruthy();
});

test("the rest of the screen stays when a part did not load", async () => {
  answer = () => Promise.resolve({ ...usage, cost: null, bySandbox: null });
  await open();
  expect(await screen.findByText("instabox did not send the cost of this workspace.")).toBeTruthy();
  expect(screen.getByText("The cost of each sandbox did not load.")).toBeTruthy();
  expect(screen.getByRole("region", { name: "In use now" })).toBeTruthy();
});

test("running time reads in minutes, then hours", () => {
  expect([0, 90, 3_570, 3_600, 5_400, 35_900, 36_000, 9_000_000].map(runTime)).toEqual(["0 min", "2 min", "1 h", "1 h", "1.5 h", "10 h", "10 h", "2,500 h"]);
});

test("compare accounts and inspect another workspace without switching or mixing up bills", async () => {
  answer = async (orgId) => {
    if (orgId === "org-me") throw new Error("No access");
    return {...usage, orgId, cost: {...cost, total: orgId === "org-b" ? 24.31 : 13.86}};
  };
  await open({...base,accounts:[...base.accounts,{id:"work", login:"beth",status:"signedIn",attention:false}]});
  await userEvent.click(await screen.findByRole("button", {name:"All accounts"}));
  expect(await screen.findByText("Unavailable")).toBeTruthy();
  const other = await screen.findByRole("button", {name:/Studio.*24.31/});
  await userEvent.click(other);
  expect(await screen.findByText("$24.31")).toBeTruthy();
  expect(screen.queryByText("$13.86")).toBeNull();
  expect(invoke).toHaveBeenCalledWith("get_usage",{account:"work",orgId:"org-b"});
  expect(invoke.mock.calls.every(([cmd]) => !["switch_org","switch_account"].includes(cmd))).toBe(true);
});

test("missing counts stay unknown and an explicit zero remains zero", async () => {
  answer = async () => ({ ...usage, disk: {used:null,max:64}, snapshots:{used:0,max:3} });
  await open();
  const limits=await screen.findByRole("region",{name:"In use now"});
  expect(within(limits).getByText("Disk").parentElement?.textContent).toContain("Unavailable");
  expect(within(limits).getByText("Snapshots").parentElement?.textContent).toContain("0 of 3");
});
