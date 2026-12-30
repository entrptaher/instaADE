# Working with multiple accounts

Use the account avatar to switch users. The adjacent menu selects a workspace when an account has several. Each user’s last workspace is remembered locally. If the server can’t confirm a saved workspace, the app retries. Wait for that check before creating a machine.

## Compare spending

Open the gauge in the footer. **Current workspace** shows the rated month in UTC, plan allowance, overage, credit balance, resource limits and the highest-cost sandboxes. **All accounts** lists signed-in users and their workspaces. Select a row to inspect it without switching your working account. Refresh asks the service for current figures without waking a machine.

- Usage is the service’s rated amount so far. The final invoice may differ. Some charges arrive later.
- An account subtotal sums the visible workspace amounts only when all are available. Shared workspaces can appear under multiple accounts. Adding those subtotals would count the same bill more than once.
- The per-machine list shows list prices and can include deleted machines. “Unavailable” means the service did not supply a value. The account list shows your sign-ins, not everyone on a team.

## Create a machine

1. Pick the user and workspace in the footer. Choose T3 Code, Orca, Rex or another installed ADE in the header. Choose **No ADE** for a plain machine.
2. Choose **New sandbox**. Check the destination, then select a Linux template or a ready snapshot. Available sizes and sleep choices depend on your plan. This tray flow excludes dedicated GPU and Mac provisioning.
3. Review the name, size and sleep policy. For custom templates on paid plans and always-on machines, confirm the separate review. If a source disappears, reselect it. Use the progress row to follow setup.
4. After opening an ADE, complete any displayed connection step. Copying a T3 pairing link can wake the machine and publish its port. Share it only with a trusted device. See [ADE behavior](ades.md).

## Account hub

Open the [interactive connection guide](account-hub.html) in a browser. It works offline. **Settings → Account hub** controls local account access for the current app session.

| Control | Desktop | Linked Dev |
| --- | --- | --- |
| Stop | Stop accepting new desktop CLI requests. Existing streams continue. | Close Dev’s temporary account links. Preview continues to serve the CLI. |
| Start | Open the local listener. | Connect to the same signed-in users in Preview. |
| Restart | Rebind the local listener. | Renew all Dev links by user ID. |

A restart never creates, deletes or suspends a sandbox. Finish active work before restarting. The separate T3 proxy handles paired connections for compatible clients. This account hub does not run a per-chat provisioning daemon. The experimental Sentinel connector and its archive behavior remain separate.

## Terminal and recovery

- Run `instaade accounts` for sign-ins and workspaces, then `instaade ls --all -i` to search for a machine. Enter prints a command without opening SSH. Use `instaade --profile NAME ssh BOX` to pin a user.
- Keep **Neither command** selected for independent terminal logins. The optional shell integration leaves plain `instabox ssh` alone. Explicit profiles work independently of the selected workspace.
- In development, keep the authorized Preview running. Start Dev after Preview loads the accounts. Reopen Dev after adding or removing a user. If Preview was restarted, use **Start hub** or **Restart hub** in Dev. Do not rebuild Preview as part of the development loop.
- A previously installed Preview can offer its older bundled CLI as an update. Keep the CLI from the same build as Dev during local testing.
- The saved pairing indicator records a previous pairing on this Mac. It does not measure live connectivity. A connection problem is not a reason to delete the machine or sign out.
