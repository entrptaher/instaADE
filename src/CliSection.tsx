import { useEffect, useState } from "react";
import { cliSelection, setCliSelection, cliStatus, installCli, toErrorView } from "./api";
import { copyText, openExternal } from "./common";
import { Check, Copy, Terminal } from "./icons";
import type { CliSelection, CliStatus } from "./types";

type View = CliStatus | { state: "checking" | "installing" } | { state: "failed"; message: string };

function description(view: View) {
  switch (view.state) {
    case "checking": return "Checking PATH…";
    case "installing": return "Setting up the command…";
    case "missing": return "Install in ~/.local/bin and update your PATH if needed.";
    case "update": return "Install the CLI included with this version of InstaADE.";
    case "needsPath": return "Installed in ~/.local/bin. Add it to your shell’s PATH.";
    case "failed": return view.message;
    case "external": return "Found " + view.path + ". Managed outside this app.";
    case "ready": return "Run instaade accounts or instaade ls --all.";
  }
}

/** Settings > Command line. Changing accounts never installs or updates the CLI. */
export default function CliSection() {
  const [view, setView] = useState<View>({ state: "checking" });
  const [copied, setCopied] = useState(false);
  const [copyError, setCopyError] = useState("");

  useEffect(() => {
    let current = true;
    cliStatus().then(
      (status) => { if (current) setView(status); },
      (err) => { if (current) setView({ state: "failed", message: toErrorView(err).message }); },
    );
    return () => { current = false; };
  }, []);

  async function install() {
    setView({ state: "installing" });
    try {
      setView(await installCli());
    } catch (err) {
      setView({ state: "failed", message: toErrorView(err).message });
    }
  }

  async function copy(command: string) {
    try {
      await copyText(Promise.resolve(command));
      setCopied(true);
      setCopyError("");
    } catch (err) {
      setCopyError(toErrorView(err).message);
    }
  }

  const failed = view.state === "failed";
  const activate = view.state === "ready" ? view.activate : null;
  return (
    <section className="section">
      <h2 className="section-label">Command line</h2>
      <div className="group">
        <div className="group-row cli-row">
          <div className="fact">
            <span className="settings-ade-label"><Terminal /> instaade</span>
            <span className={failed ? "small red" : "small muted"} role={failed ? "alert" : "status"}>
              {description(view)}
            </span>
          </div>
          {view.state === "ready" || view.state === "external" ? (
            <span className="ok"><Check /> On PATH</span>
          ) : (
            <button className="btn sm" disabled={view.state === "checking" || view.state === "installing"} onClick={install}>
              {failed ? "Try again" : view.state === "update" ? "Update CLI" : "Add to PATH"}
            </button>
          )}
        </div>
        {view.state === "ready" && <FollowChoice />}
        {activate && (
          <div className="group-row cli-row">
            <span className="small muted">Already in a terminal? Paste this command there.</span>
            <button className="btn sm" title={activate} onClick={() => copy(activate)}>
              {copied ? <><Check /> Copied</> : <><Copy /> Copy command</>}
            </button>
          </div>
        )}
        {copyError && <span className="group-row small red" role="alert">{copyError}</span>}
        {view.state === "ready" && !view.instabox && (
          <div className="group-row cli-row">
            <span className="small muted">Sandbox commands also need the instabox CLI.</span>
            <button className="btn sm" onClick={() => openExternal("https://instabox.sh/docs/quickstart")}>Get instabox</button>
          </div>
        )}
      </div>
    </section>
  );
}

function FollowChoice() {
  const [choice, setChoice] = useState<CliSelection | null>(null);
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");
  const canHook = !navigator.userAgent.includes("Windows");
  useEffect(() => {
    let here = true;
    cliSelection().then(
      (value) => { if (here) setChoice(value); },
      (err) => { if (here) setError(toErrorView(err).message); },
    );
    return () => { here = false; };
  }, []);

  async function save(mode: string) {
    setBusy(true);
    setError("");
    setMessage("");
    try {
      const next = await setCliSelection(mode !== "none", mode === "both");
      setChoice(next);
      setConfirm(false);
      if (next.shell) setMessage("Open a new terminal to use both commands.");
    } catch (err) {
      setError(toErrorView(err).message);
    } finally {
      setBusy(false);
    }
  }

  const mode = choice?.shell ? "both" : choice?.follow ? "instaade" : choice?.profile ? "profile" : "none";
  return (
    <div className="group-row cli-row cli-selection">
      <label htmlFor="cli-follow">Follow the account menu</label>
      <select id="cli-follow" disabled={busy || !choice} value={confirm ? "both" : mode}
        onChange={(e) => {
          const value = e.target.value;
          setConfirm(value === "both" && !choice?.shell);
          if (value !== "both" && value !== mode) void save(value);
        }}>
        <option value="none">Neither command</option>
        <option value="instaade">instaade only</option>
        {canHook && <option value="both">instaade and instabox</option>}
        {choice?.profile && <option value="profile">Pinned to {choice.profile}</option>}
      </select>
      {confirm ? (
        <>
          <span className="small muted">Add an instabox function to your shell startup file? New terminals follow the desktop account. Saved instabox ssh commands keep their original login. Run command instabox to bypass it.</span>
          <div className="row-buttons">
            <button className="btn sm" disabled={busy} onClick={() => setConfirm(false)}>Cancel</button>
            <button className="btn sm primary" disabled={busy} onClick={() => save("both")}>Enable both</button>
          </div>
        </>
      ) : (
        <span className="small muted">{choice?.follow ? "Keep InstaADE open. Use --profile to pick another account." : choice?.profile ? "The CLI uses the profile you pinned in the terminal." : "Switching accounts here leaves your terminal alone."}</span>
      )}
      {message && <span className="small muted" role="status">{message}</span>}
      {error && <span className="small red" role="alert">{error}</span>}
    </div>
  );
}
