import { useCallback, useEffect, useState } from "react";
import { usageAccounts, getUsage, toErrorView } from "./api";
import { cap } from "./common";
import { Spinner } from "./icons";
import type { AccountView, OrgView, AppState, UsageCount, UsageView } from "./types";

/** Sandboxes that show before "Show all". */
const FIRST = 5;

const usd = (n: number) => n.toLocaleString("en-US", { style: "currency", currency: "USD" });
/** An amount that is not nothing never reads $0.00. */
const cost = (n: number) => (n > 0 && n < 0.01 ? "< $0.01" : usd(n));
/** Under half a cent: left out of the parts. */
const shows = (n: number) => n >= 0.005;

export function runTime(seconds: number): string {
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes} min`;
  const hours = seconds / 3600;
  return `${hours < 10 ? Math.round(hours * 10) / 10 : Math.round(hours).toLocaleString("en-US")} h`;
}

const counted = (c: UsageCount, unit = "") => c.used === null ? "Unavailable" :
  `${Math.round(c.used).toLocaleString("en-US")}${c.max === null ? "" : ` of ${c.max.toLocaleString("en-US")}`}${unit}`;

/** instabox counts a month in UTC, so its name is that of its first day there. */
const monthOf = (iso: string) => new Date(iso).toLocaleDateString("en-US", { month: "long", year: "numeric", timeZone: "UTC" });
const dayOf = (iso: string) => new Date(iso).toLocaleDateString("en-US", { month: "short", day: "numeric" });
const timeOf = (iso: string) => new Date(iso).toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" });

function Fact({ label, value, tone }: { label: string; value: string; tone?: "amber" }) {
  return (
    <div className="group-row plain">
      <dt className="muted">{label}</dt>
      <dd className={`usage-value${tone ? ` ${tone}` : ""}`}>{value}</dd>
    </div>
  );
}

function Month({ usage, free }: { usage: UsageView; free: boolean }) {
  const c = usage.cost;
  if (free) {
    return (
      <dl className="group">
        <Fact label="Cost" value="Free" />
        {c && c.freeHours > 0 && <Fact label="Running time" value={runTime(c.freeHours * 3600)} />}
      </dl>
    );
  }
  if (!c) return <p className="small muted">instabox did not send the cost of this workspace.</p>;
  const parts: [string, number][] = [
    ["Compute", c.compute],
    ["GPU", c.gpu],
    ["Mac", c.mac],
    ["Disk", c.disk],
    ["Traffic", c.traffic],
    ["Other", c.other],
  ];
  const over = shows(c.over);
  return (
    <div className="group">
      <div className="usage-total">
        <div className="usage-total-line">
          <span className="usage-amount">{cost(c.total)}</span>
          {c.included > 0 && <span className="small muted">{usd(c.included)} included</span>}
        </div>
        {c.included > 0 && (
          <div
            className={`usage-bar${over ? " over" : ""}`}
            role="meter"
            aria-label="Used of what the plan includes"
            aria-valuemin={0}
            aria-valuemax={c.included}
            aria-valuenow={Math.min(c.total, c.included)}
            aria-valuetext={`${cost(c.total)} of ${usd(c.included)}`}
          >
            <span style={{ width: `${Math.min(100, (c.total / c.included) * 100)}%` }} />
          </div>
        )}
      </div>
      <dl>
        {parts.filter(([, n]) => shows(n)).map(([label, n]) => (
          <Fact key={label} label={label} value={usd(n)} />
        ))}
        {over && <Fact label="Over the included amount" value={usd(c.over)} tone="amber" />}
        {shows(c.credits) && <Fact label={c.creditsExpire ? `Credits, until ${dayOf(c.creditsExpire)}` : "Credits"} value={usd(c.credits)} />}
      </dl>
    </div>
  );
}

function BySandbox({ usage, free }: { usage: UsageView; free: boolean }) {
  const [all, setAll] = useState(false);
  if (!usage.bySandbox) return <p className="small muted">The cost of each sandbox did not load.</p>;
  // One that neither ran nor cost anything this month says nothing.
  const rows = usage.bySandbox.filter((s) => s.usd > 0 || s.runningSeconds > 0);
  if (!rows.length) return <p className="small muted">No sandbox ran this month.</p>;
  const shown = all ? rows : rows.slice(0, FIRST);
  return (
    <>
      <ul className="group" aria-label="Sandboxes this month">
        {shown.map((s) => (
          <li key={s.id} className="group-row plain usage-sandbox">
            <div className="fact">
              <span className="ellipsis" title={s.name ?? s.id}>{s.name ?? s.id}</span>
              <span className="small muted">
                {runTime(s.runningSeconds)}
                {s.deleted && " · Deleted"}
              </span>
            </div>
            {!free && <span className="usage-value">{cost(s.usd)}</span>}
          </li>
        ))}
      </ul>
      {rows.length > shown.length && (
        <button className="btn" onClick={() => setAll(true)}>
          Show all {rows.length}
        </button>
      )}
      {all && usage.more > 0 && <p className="small muted">And {usage.more.toLocaleString("en-US")} more that used less compute.</p>}
      {!free && <p className="small muted">List prices, before what the plan includes.</p>}
    </>
  );
}

/** What the selected workspace used this month. Read when the screen opens and on Refresh, never
 * on a timer: instabox itself counts once an hour. Keyed by the workspace, so the numbers of one
 * never show under the name of another. */
type Scope = { account: AccountView; org: OrgView };

function UsageIndex({ onPick }: { onPick: (scope: Scope) => void }) {
  const [accounts, setAccounts] = useState<[AccountView, OrgView[]][]>();
  const [totals, setTotals] = useState<Record<string, number | null>>({});
  const [error, setError] = useState("");
  const [generation, refresh] = useState(0);
  const [busy, setBusy] = useState(true);
  const key = (account: AccountView, org: OrgView) => JSON.stringify([account.id, org.id]);
  useEffect(() => {
    let active = true;
    setBusy(true);
    setError("");
    setTotals({});
    void usageAccounts().then(async (rows) => {
      if (!active) return;
      setAccounts(rows);
      const queue = rows.flatMap(([a, orgs]) => orgs.map((org) => ({ a, org })));
      // Bound requests even on a team with dozens of workspaces.
      const next = async () => {
        while (active && queue.length) {
          const { a, org } = queue.shift()!;
          let total: number | null = null;
          try {
            const result = await getUsage(a.id, org.id, true);
            if (result.orgId === org.id && result.cost) {
              total = result.cost.total;
            }
          } catch { /* Each row can be opened to inspect or retry its error. */ }
          if (active) setTotals((old) => ({ ...old, [key(a, org)]: total }));
        }
      };
      await Promise.all([next(), next(), next()]);
    }).catch((e) => { if (active) setError(toErrorView(e).message); })
      .finally(() => { if (active) setBusy(false); });
    return () => { active = false; };
  }, [generation]);

  const subtotal = (account: AccountView, orgs: OrgView[]) => {
    const values = orgs.map((org) => totals[key(account, org)]);
    if (values.length < 2 || values.some((v) => v == null)) return null;
    return <span className="usage-value">{cost(values.reduce<number>((sum, v) => sum + (v ?? 0), 0))}</span>;
  };
  const amount = (account: AccountView, org: OrgView) => {
    const value = totals[key(account, org)];
    if (value === undefined) return <Spinner />;
    if (value === null) return "Unavailable";
    return org.tier === "free" && value === 0 ? "Free" : cost(value);
  };
  return <div className="stack usage-index">
    <div className="section-head">
      <h2 className="section-label">This month · USD</h2>
      <button className="btn sm" disabled={busy} onClick={() => refresh(generation + 1)}>
        {busy ? <><Spinner /> Loading</> : "Refresh"}
      </button>
    </div>
    {error && <p className="small red" role="alert">{error}</p>}
    {accounts?.map(([account, orgs]) => (
      <section className="section" key={account.id}>
        <div className="section-head">
          <h3 className="usage-login" title={account.login ?? ""}>{account.login ?? "Unknown account"}</h3>
          {subtotal(account, orgs)}
        </div>
        {orgs.length === 0 ? <p className="small muted">{account.status === "signedIn" ? "Workspaces unavailable. Refresh to retry." : "Sign in to view usage."}</p> :
          <div className="group">{orgs.map((org) => (
            <button className="group-row usage-link" key={org.id} onClick={() => onPick({ account, org })}>
              <span className="fact"><span className="ellipsis">{org.name || "Personal"}</span>
                <span className="small muted">{cap(org.tier)}</span></span>
              <span className="usage-value">{amount(account, org)}</span>
              <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true"><path d="m6 3 5 5-5 5" fill="none" stroke="currentColor" strokeWidth="1.5"/></svg>
            </button>))}</div>}
      </section>))}
    <p className="small muted">Workspace usage before plan allowances and credits. Each account total includes its shared workspaces. The same workspace may appear under multiple accounts.</p>
  </div>;
}

export default function Usage({ state }: { state: AppState }) {
  const [page, setPage] = useState<"current" | "all" | Scope>("current");
  const org = typeof page === "object" ? page.org : state.orgs.find((o) => o.id === state.orgId);
  const account = typeof page === "object" ? page.account : state.accounts.find((a) => a.id === state.accountId);
  const available = account && state.accounts.some((a) => a.id === account.id && a.login === account.login && a.status === "signedIn");
  return <div className="scroll settings-view usage-view">
    <div className="stack">
      <div className="seg usage-tabs" role="group" aria-label="Usage scope">
        <button aria-pressed={page === "current"} onClick={() => setPage("current")}>Current workspace</button>
        <button aria-pressed={page !== "current"} onClick={() => setPage("all")}>All accounts</button>
      </div>
      {typeof page === "object" && <button className="btn sm usage-return" onClick={() => setPage("all")}>Back to all accounts</button>}
      {page === "all" ? <UsageIndex key={JSON.stringify(state.accounts.map((a) => [a.id,a.login,a.status]))} onPick={setPage} /> :
        available && org ? <WorkspaceUsage key={JSON.stringify([account.id,org.id])} account={account} org={org} /> :
          <p className="small muted">Select an available workspace to see usage.</p>}
    </div>
  </div>;
}

function WorkspaceUsage({ account, org }: Scope) {
  const accountId = account.id;
  const orgId = org.id;
  const [usage, setUsage] = useState<UsageView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [asks, setAsks] = useState(0);
  const [loading, setLoading] = useState(true);
  useEffect(() => {
    if (!orgId) return;
    let live = true;
    getUsage(accountId, orgId).then(
      (u) => {
        if (!live) return;
        if (u.orgId !== orgId) {
          setError("The server returned a different workspace. Refresh to retry.");
          setLoading(false);
          return;
        }
        setUsage(u);
        setLoading(false);
      },
      (e) => {
        if (!live) return;
        setError(toErrorView(e).message);
        setLoading(false);
      },
    );
    return () => {
      live = false;
    };
  }, [accountId, orgId, asks]);
  const refresh = useCallback(() => {
    setError(null);
    setLoading(true);
    setAsks((n) => n + 1);
  }, []);
  const free = org.tier === "free" && usage?.cost?.total === 0;

  return (
    <>
        <span className="small muted ellipsis" title={account.login ?? ""}>{account.login}</span>
        <div className="usage-workspace">
          {org && <span className="plan-badge">{cap(org.tier)}</span>}
          <span className="ellipsis grow" title={org?.name}>{org?.name ?? "Workspace"}</span>
          <button className="btn sm" disabled={loading} onClick={refresh}>
            {loading && usage && <Spinner />}
            {error ? "Try again" : "Refresh"}
          </button>
        </div>
        {error && (
          <p className="small red" role="alert">
            {error}
          </p>
        )}
        {loading && !usage && (
          <p className="small muted repo-loading" role="status">
            <Spinner />
            Loading the usage…
          </p>
        )}
        {usage && (
          <>
            <section className="section" aria-label="This month">
              <div className="section-head">
                <h2 className="section-label">{usage.cost ? monthOf(usage.cost.monthStart) : "This month"}</h2>
                {usage.cost?.ratedUntil && <span className="small muted">{dayOf(usage.cost.ratedUntil)} · {timeOf(usage.cost.ratedUntil)}</span>}
              </div>
              <Month usage={usage} free={free} />
            </section>
            <section className="section" aria-label="In use now">
              <h2 className="section-label">In use now</h2>
              <dl className="group">
                <Fact label="Sandboxes" value={counted(usage.sandboxes)} />
                <Fact label="Snapshots" value={counted(usage.snapshots)} />
                <Fact label="Disk" value={counted(usage.disk, " GB")} />
              </dl>
            </section>
            <section className="section" aria-label="By sandbox">
              <h2 className="section-label">By sandbox, this month</h2>
              <BySandbox usage={usage} free={free} />
            </section>
          </>
        )}
    </>
  );
}
