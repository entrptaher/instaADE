import { useId, useState } from "react";
import type { FormEvent } from "react";
import type { createSandbox } from "./api";
import { adeName, inTerminal, terminalApp } from "./ades";
import type { Mode } from "./ades";
import { thisComputer } from "./common";
import type { Run } from "./common";
import Progress from "./Progress";
import type { AdeId, AppState, SandboxView, SleepChoice } from "./types";

export type CreateArgs = Parameters<typeof createSandbox>[1];

/** The server's default idle time (30 min), else the first choice that sleeps at all. */
export function defaultSleep(choices: SleepChoice[]): number {
  if (choices.some((c) => c.seconds === 1800)) return 1800;
  return choices.find((c) => c.seconds !== 0)?.seconds ?? 1800;
}

/** The name an empty Name field creates, shown in it in grey: dev-1, dev-2 and so on, the first
 * that no sandbox in the list has (upper or lower case). */
export function suggestedName(sandboxes: SandboxView[]): string {
  const taken = new Set(sandboxes.map((s) => s.name.toLowerCase()));
  let n = 1;
  while (taken.has(`dev-${n}`)) n++;
  return `dev-${n}`;
}

const FREE_SIZE = "4 vCPU / 8 GB";

/** What the create sets up, by mode. */
function setupText(state: AppState, mode: Mode): string | null {
  if (mode === "instabox") return null;
  if (mode === "t3") {
    return `Installs T3${state.t3 ? ` ${state.t3}` : ""}, the same version as T3 Code on ${thisComputer()}. Then the sandbox opens in T3 Code.`;
  }
  const name = adeName(state, mode);
  if (mode === "paradev") return `Sets the new sandbox up as a host with ${name}'s CLI, then opens a session on it. Without a signed-in CLI, you set it up in ${name}.`;
  if (mode === "paseo") return `Installs the ${name} daemon on the sandbox and opens ${name}, where you add the sandbox once.`;
  if (mode === "rex") return `Installs the ${name} server on the sandbox and opens ${name}, where you add the sandbox once.`;
  if (inTerminal(mode)) {
    // Herdr opens in Herdr Desktop when it is here.
    const app = terminalApp(state, mode);
    return `Installs ${name} on the sandbox. Then it opens in ${app ? app.name : `a terminal on ${thisComputer()}`}.`;
  }
  return `Sets the sandbox up for ${name}. Then it opens in ${name}.`;
}

interface Props {
  state: AppState;
  run: Run;
  /** The ADE the create sets up; plain Instabox sets none up. */
  mode: Mode;
  onConnect: (id: string, ade: AdeId) => void;
  /** Starts the create; the app returns to the list. */
  onCreate: (args: CreateArgs, sizeLabel: string) => void;
  onBack: () => void;
}

const cols = (n: number) => ({ gridTemplateColumns: `repeat(${n <= 3 ? Math.max(n, 1) : 2}, minmax(0, 1fr))` });

export default function NewSandbox({ state, run, mode, onConnect, onCreate, onBack }: Props) {
  const info = setupText(state, mode);
  const free = state.tier === "free";
  const fromId = useId();
  const sizeId = useId();
  const [name, setName] = useState("");
  const [fromSnapshot, setFromSnapshot] = useState(false);
  const [template, setTemplate] = useState("agent-browser");
  const [workspace] = useState(state.orgId);
  const [confirm, setConfirm] = useState("");
  const templates = state.linuxTemplates ?? [];
  const workspaceName = state.orgs.find((o) => o.id === state.orgId)?.name;
  // Refresh must never silently substitute a different source or size.
  const [pickedSnapshot, setPickedSnapshot] = useState("");
  const [pickedSize, setPickedSize] = useState("");
  const [pickedSleep, setPickedSleep] = useState<number | null>(null);

  const snapshotId = state.snapshots.some((s) => s.id === pickedSnapshot) ? pickedSnapshot : "";
  const size = pickedSize ? state.sizes.find((z) => z.label === pickedSize) : state.sizes[0];
  const validSource = fromSnapshot ? !!snapshotId : template === "agent-browser" || templates.includes(template);
  const stale = workspace !== state.orgId || !workspace;
  const validSleep = free || pickedSleep === null || state.sleepChoices.some((s) => s.seconds === pickedSleep);
  const sleep =
    pickedSleep !== null && state.sleepChoices.some((c) => c.seconds === pickedSleep) ? pickedSleep : defaultSleep(state.sleepChoices);
  const working = state.progress !== null && state.progress.step !== "done" && !state.progress.error;
  // A failed create left a sandbox: offer only Retry on it (or Dismiss), not a second one.
  const failedWithSandbox = !!state.progress?.machineId && !!state.progress.error;
  // An empty field creates the name it shows in grey. A field of spaces shows none, so it creates none.
  const suggested = suggestedName(state.sandboxes);
  const newName = name === "" ? suggested : name.trim();
  const canCreate =
    newName !== "" &&
    !working &&
    !failedWithSandbox &&
    (free || size !== undefined) &&
    validSource && validSleep && !stale;
  const choice = JSON.stringify([newName,workspace,fromSnapshot ? snapshotId : template,fromSnapshot,size?.label,sleep,free,mode]);
  const review = !free && (sleep === 0 || (!fromSnapshot && template !== "agent-browser"));
  const confirming = review && confirm === choice;

  const submit = (approved = false) => {
    if (!canCreate || !workspace || (!free && !size)) return;
    if (review && (!confirming || !approved)) {
      setConfirm(choice);
      return;
    }
    const selected = free ? {vcpus: 4, memMiB: 8192, label: FREE_SIZE} : size;
    if (!selected) return;
    onCreate(
      {
        name: newName,
        expectedOrg: workspace,
        templateId: !fromSnapshot && template !== "agent-browser" ? template : undefined,
        snapshotId: fromSnapshot ? snapshotId : undefined,
        vcpus: selected.vcpus,
        memMiB: selected.memMiB,
        autoSuspendAfterSeconds: free ? 1800 : sleep,
        ade: mode === "instabox" ? undefined : mode,
      },
      selected.label,
    );
  };

  return (
    <form className="view-form" onSubmit={(e: FormEvent) => { e.preventDefault(); submit(); }}>
      <div className="scroll">
        <div className="stack">
          <div className="creation-context">
            <strong className="ellipsis">{workspaceName || "Workspace"}</strong>
            <span className="small muted ellipsis">{state.login}</span>
          </div>
          {stale && <p role="alert" className="small red">Workspace changed. Go back and reopen New sandbox.</p>}
          <div className="field">
            <label htmlFor="sb-name" className="section-label">
              Name
            </label>
            <input id="sb-name" className="input" value={name} onChange={(e) => setName(e.target.value)} placeholder={suggested} autoComplete="off" />
          </div>

          <div className="field">
            <span id={fromId} className="section-label">
              Start from
            </span>
            <div className="seg" role="group" aria-labelledby={fromId} style={cols(2)}>
              <button type="button" aria-pressed={!fromSnapshot} onClick={() => setFromSnapshot(false)}>
                {templates.length ? "Linux template" : "Standard Linux"}
              </button>
              <button type="button" aria-pressed={fromSnapshot} disabled={state.snapshots.length === 0} onClick={() => { setFromSnapshot(true); if (!pickedSnapshot) setPickedSnapshot(state.snapshots[0]?.id ?? ""); }}>
                My snapshot
              </button>
            </div>
            {!fromSnapshot && templates.length > 0 && (
              <select aria-label="Linux template" className="select wide" value={validSource ? template : ""} onChange={(e) => setTemplate(e.target.value)}>
                {!validSource && <option value="" disabled>Select another template</option>}
                <option value="agent-browser">Standard Linux · agent-browser</option>
                {templates.filter((id) => id !== "agent-browser").map((id) => <option key={id} value={id}>{id}</option>)}
              </select>
            )}
            {fromSnapshot && (
              <select aria-label="Snapshot" className="select wide" value={snapshotId} onChange={(e) => setPickedSnapshot(e.target.value)}>
                {!snapshotId && <option value="" disabled>Select another snapshot</option>}
                {state.snapshots.map((s) => (
                  <option key={s.id} value={s.id}>
                    {s.name}
                  </option>
                ))}
              </select>
            )}
          </div>

          <div className="field">
            <span id={sizeId} className="section-label">
              Size
            </span>
            <div className="seg" role="group" aria-labelledby={sizeId} style={cols(free ? 1 : state.sizes.length)}>
              {free ? (
                <button type="button" aria-pressed={true} disabled>
                  {FREE_SIZE}
                </button>
              ) : (
                state.sizes.map((z) => (
                  <button type="button" key={z.label} aria-pressed={z.label === size?.label} onClick={() => setPickedSize(z.label)}>
                    {z.label}
                  </button>
                ))
              )}
            </div>
          </div>

          <div className="field">
            <div className="inline-field">
              <label htmlFor="sb-sleep" className="section-label">
                Auto sleep
              </label>
              <select
                id="sb-sleep"
                className="select"
                disabled={free}
                value={free ? "free" : validSleep ? sleep : ""}
                onChange={(e) => setPickedSleep(Number(e.target.value))}
              >
                {!validSleep && <option value="" disabled>Choose auto sleep</option>}
                {free ? (
                  <option value="free">After 30 min</option>
                ) : (
                  state.sleepChoices.map((s) => (
                    <option key={s.seconds} value={s.seconds}>
                      {s.label}
                    </option>
                  ))
                )}
              </select>
            </div>
          </div>

          {!validSource && <p role="alert" className="small red">Your selected source is unavailable. Choose another to continue.</p>}
          {(!validSleep || (!free && !size)) && <p role="alert" className="small red">Your plan options changed. Review the size and auto sleep.</p>}
          {info && <p className="info">{info}</p>}

          {state.progress && (
            <div className="field">
              <h2 className="section-label">Setting up a sandbox</h2>
              <Progress state={state} run={run} mode={mode} onConnect={onConnect} />
            </div>
          )}
        </div>
      </div>
      {confirming && <div className="create-review" role="status">
        <strong>Create {newName} in {workspaceName}?</strong>
        <span>{fromSnapshot ? state.snapshots.find((s) => s.id === snapshotId)?.name : template} · {size?.label}</span>
        <span>{sleep === 0 ? "Auto sleep is off. Charges can continue while idle." : "Usage counts toward your workspace plan."}</span>
        <button type="button" className="btn md primary" onClick={(e) => { if (e.detail < 2) submit(true); }}>Confirm creation</button>
      </div>}
      <div className="foot actions">
        <button type="button" className="btn md" onClick={confirming ? () => setConfirm("") : onBack}>
          {confirming ? "Edit" : "Cancel"}
        </button>
        {!confirming && <button type="submit" className="btn md primary" disabled={!canCreate}>
          Create sandbox
        </button>}
      </div>
    </form>
  );
}
