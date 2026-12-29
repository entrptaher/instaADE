import { useEffect, useState } from "react";
import { cliStatus, installCli, toErrorView } from "./api";
import { copyText, openExternal } from "./common";
import { Check, Copy, Terminal } from "./icons";
import type { CliStatus } from "./types";

type View = CliStatus | { state: "checking" | "installing" } | { state: "failed"; message: string };

function description(view: View) {
  switch (view.state) {
    case "checking": return "Checking PATH…";
    case "installing": return "Setting up the command…";
    case "missing": return "Install in ~/.local/bin and update your PATH if needed.";
    case "update": return "Install the CLI included with this version of InstaADE.";
    case "needsPath": return "Installed in ~/.local/bin. Add it to your shell’s PATH.";
    case "failed": return view.message;
    case "ready": return "Try instaade profile help in a new terminal.";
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
          {view.state === "ready" ? (
            <span className="ok"><Check /> On PATH</span>
          ) : (
            <button className="btn sm" disabled={view.state === "checking" || view.state === "installing"} onClick={install}>
              {failed ? "Try again" : view.state === "update" ? "Update CLI" : "Add to PATH"}
            </button>
          )}
        </div>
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
