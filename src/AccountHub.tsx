import { useEffect, useState } from "react";
import { accountHub, toErrorView } from "./api";
import { Spinner } from "./icons";
import type { AppState } from "./types";

type Action = "start" | "restart" | "stop";

export default function AccountHub({ state }: { state: AppState }) {
  const [online, setOnline] = useState<boolean>();
  const [confirm, ask] = useState<Action>();
  const [pending, setPending] = useState<Action>();
  const [error, setError] = useState("");
  useEffect(() => {
    let live = true;
    if (!pending) {
      const read = () => accountHub("status").then(
        (ok) => { if (live) setOnline(ok); },
        (e) => { if (live) { setOnline(false); setError(toErrorView(e).message); } },
      );
      void read();
      const timer = setInterval(read, 10000);
      return () => { live = false; clearInterval(timer); };
    }
  }, [pending]);

  async function apply(action: Action) {
    if (pending) return;
    ask(undefined);
    setPending(action);
    setError("");
    try { setOnline(await accountHub(action)); }
    catch (e) { setError(toErrorView(e).message); }
    finally { setPending(undefined); }
  }

  const linked = state.linkedDev;
  const status = pending ? { start: "Starting", restart: "Reconnecting", stop: "Stopping" }[pending]
    : online === undefined ? "Checking" : online ? "Running" : "Offline";
  return (
    <section className="section" aria-label="Account hub">
      <div className="section-head">
        <h2 className="section-label">Account hub</h2>
        <span className="hub-status small" role="status">
          {pending || online === undefined ? <Spinner /> : <span className={online ? "dot running" : "dot paused"} aria-hidden="true" />}
          {status}
        </span>
      </div>
      <div className="group">
        <div className="group-row plain">
          <div className="fact">
            <strong>{linked ? "Preview → Dev" : "Desktop → CLI"}</strong>
            <span className="small muted">{linked ? "Private account connections on this Mac" : "Local access for new terminal commands"}</span>
          </div>
        </div>
        <div className="group-row plain hub-buttons">
          {confirm ? <>
            <span className="small" role="alert">
              {linked ? "Dev will disconnect from Preview. Finish any active work first." : "New desktop CLI requests will be unavailable. Running commands keep their connection."}
              {" "}Your machines will keep running.
            </span>
            <div className="row-buttons">
              <button className="btn" onClick={() => ask(undefined)}>Cancel</button>
              <button className="btn" onClick={() => void apply(confirm)}>Confirm {confirm}</button>
            </div>
          </> : online ? <>
            <button className="btn" disabled={!!pending} onClick={() => ask("restart")}>Restart hub</button>
            <button className="btn" disabled={!!pending} onClick={() => ask("stop")}>Stop hub</button>
          </> : <button className="btn" disabled={!!pending || online === undefined} onClick={() => void apply("start")}>Start hub</button>}
        </div>
      </div>
      {error && <p role="alert" className="small red">{error}</p>}
      <details className="hub-help small">
        <summary>How the hub works</summary>
        <p>{linked ? "Preview holds your sign-ins. Dev opens a temporary connection per account. Restart reconnects those accounts by user ID. Reopen Dev after adding or removing an account." :
          "A terminal command chooses one account and keeps it for that command. Switching accounts does not move credentials or change an active connection."}</p>
        <p>The hub starts with the app. Stopping it leaves T3 Code, SSH and sandbox billing alone. Pause a machine from its row to stop compute.</p>
      </details>
    </section>
  );
}
