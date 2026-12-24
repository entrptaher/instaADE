import { useCallback, useEffect, useState } from "react";
import { getUsage, toErrorView } from "./api";
import { cap } from "./common";
import { Spinner } from "./icons";
import type { AppState, UsageCount, UsageView } from "./types";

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

const counted = (c: UsageCount, unit = "") =>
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
export default function Usage({ state }: { state: AppState }) {
  const org = state.orgs.find((o) => o.id === state.orgId);
  const { accountId, orgId } = state;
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
  const free = org?.tier === "free";

  return (
    <div className="scroll settings-view usage-view">
      <div className="stack">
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
                {usage.cost?.ratedUntil && <span className="small muted">Counted up to {timeOf(usage.cost.ratedUntil)}</span>}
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
      </div>
    </div>
  );
}
