# Team execution and live activity

## Follow a chat

On a wide chat pane (880 points or more), a team turn opens a resizable panel on the right. The panel shows the current orchestrator, current phase, running and queued assignments, and the eight most recent handoffs. For a narrower window, check the inline task list. Expand a report there to see the result.

Each timer counts wall time since that specialist started its attempt. Waiting for approval or capacity does not count. A replacement starts at zero. A handoff records dispatch or return through the team engine. It does not imply a separate model call or a direct conversation between agents. Tool activity depends on provider support. The panel uses existing status polls and closes when the turn ends. Expand **Team activity** below the latest reply to see durations and handoffs for a turn that finished while you were watching. This compact recap is kept in desktop memory only.

## Set up a team

1. Choose an orchestrator to answer routine questions and assign work. The advisor is optional.
2. For major changes, use a dedicated `planner` for architecture. Developers receive a bounded summary of earlier reports.
3. Assign implementation to one or more developers. Shared-folder CLI assignments run one at a time unless isolated.
4. Add a dedicated `reviewer` for a final check. Ask it to identify what it could verify directly.

Only assigned roles run. In each batch, dedicated planners go first, general workers follow and dedicated reviewers go last. An agent with multiple specialist roles stays in the general group. Planning and review request read-only folder access and omit extra editor tools. The orchestrator's optional report review is separate. Its follow-ups share the original task count budget.

## Draw the flow

By default the orchestrator decides who does what. On the **Team** page you can instead draw the stages that real work goes through. **Suggest a flow** builds Plan → Build → Checks → Review from the plans your AIs report, shows who would do what, and changes nothing until you press **Use it**. It turns no permission on and never picks a paid API key for a stage.

- Small questions are still answered by the orchestrator. Anything it would hand out goes through the flow as one short brief.
- A **step** is a role, so preferred AIs, stand-ins and usage limits work as usual. **Checks** runs your workspace checks. At **Done** the orchestrator writes the answer.
- Arrows are *Then*, *Approved*, *Changes asked*, *Checks passed*, *Checks failed* and *No AI available*. Changes are asked when a report starts with `BLOCKED:`. With checks not set up, or nothing changed, checks count as passed. *No AI available* is followed only when every AI for the role has failed or is past your limit.
- Several matching arrows run at once, and a box waits for the running boxes that lead to it.
- The flow replaces the orchestrator's report review. The number of stage runs in one reply is capped by the task limit; a flow that reaches it, or ends without reaching Done, leaves the reply marked incomplete with the reports.
- Drag boxes to move them. Click a box, or its name under the chart, to edit it from the keyboard. A change is saved once the flow can run; until then the reason is shown.
- Scheduled runs and the command line do not use the flow.

## Incomplete work

A specialist can return `BLOCKED: reason` at the start of its report. A blocked or failed assignment stops later stages after the current batch settles. A failed head review also prevents automatic commits. The desktop stores the partial report in chat. Inspect the changes before retrying. Local edits are preserved. A successful report alone does not prove the project compiles.

The turn API adds `coordinator`, `elapsed` (seconds indexed like `steps`) and `routes`. Handle `partial` as a terminal state with an answer. The last 24 handoffs are retained per turn.

## Retry an interrupted chat

After a specialist returns, the server saves a short progress note next to that chat's history. Resend the same unanswered message in the same chat to include that note as context. The team is asked to check files before repeating work. This is a fresh attempt, not a replay of commands. Attach files again when needed. A different message or a saved answer clears the note.

A replacement waits for its own concurrency slot. After a quota error the worker skips fallback aliases with the same recognized CLI, account and model for that assignment. Separate models may still share provider limits.

## Parallel development

Enable **Folder & Git → Git worktrees** to use separate Git checkouts for eligible chat assignments. Use a clean repository root with at least one commit, at least two independent file-capable CLI assignments, no attached editor tools and a parallel limit of two or higher. Other batches use the normal queue. Git worktrees also affect scheduled runs.

Workers start from the same revision. Hive-Mind checks for overlapping paths, changed branch history and changes in the original folder, then checks and applies one combined patch. This leaves the original index alone. Automatic commits, if enabled, happen later. Keep automatic commits disabled if you need to run a build yourself first. Git patch checks do not run project tests.

Inspect retained checkouts with `git worktree list`. They take disk space and may contain uncommitted files. Keep `.hive/` out of version control. Review changes before removing checkouts. Git worktrees are not a sandbox.

## Scheduled runs

Scheduled runs use explicit dependencies and can use isolated worktrees. Dependency summaries split three quarters of the reference budget evenly. Remaining space goes to vault notes. Empty or blocked replies fail the task. Dependent tasks wait for successful completion.

## Check a build

Run `cargo test --all-targets`. With a disposable workspace, delegate a design, a code change and a review. Confirm the developer receives the design and the reviewer sees the developer's report. Repeat with a worker returning `BLOCKED: missing input`. Check that the review never starts, the partial report survives reopening the chat, and Git HEAD is unchanged. Try a narrow window and a takeover to check the timers.

## Ponytail

The PonyTail card on the **Team** page links to the upstream project. The switch defaults to **On** for new and existing workspaces. Turn it off to omit the prompt from subsequent requests. The corresponding setting is `team.ponytail`.

Hive-Mind includes the guidance for agents with the coder, planner or reviewer role in chat and scheduled work. Coordinating and advising do not add the prompt. It encourages reuse and small complete changes without dropping requested work or tests.

Hive-Mind bundles an adaptation of the [compact Ponytail prompt](https://github.com/dietrichgebert/ponytail/blob/4b36f09c2754e7663f93afe1ee8b79b684e59356/AGENTS.md) by DietrichGebert under its [MIT license](../third-party/ponytail/LICENSE). The adaptation keeps structured team replies intact. No plugin install, background hooks, usage tracking or additional model calls are required. This integration uses the default coding approach only.

## Chat toolbar

The toolbar follows the workspace setting until you choose Off, Lite, Full or Ultra for that chat session. Reset restores the workspace default. Lite gives short reuse guidance. Full applies the bundled prompt. Ultra also asks the model to question unnecessary complexity. Only coding roles receive these instructions.

Review and Audit insert editable requests into the composer. Neither sends the message automatically. Compact reduces the conversation history budget to one quarter of normal for subsequent turns, leaving saved history unchanged. Board shows the eight most recent measured replies. Copy puts the usage summary on the clipboard.

The desktop tracks completed replies during the current session. Agent time adds up the time spent in model calls, including parallel calls. Hover over the figures for coverage. A dash means no figure was reported. Prices are provider-reported estimates where available, not subscription charges. Token totals can be partial and exclude separately reported cache counts.

## Checks

A check is a command that must pass after the AIs change files, such as `cargo test`. Add them on **Folder & Git → Checks**, or as `checks` in `hive.json`:

```json
"checks": [{"program": "cargo", "args": ["test"]}, {"program": "npm", "args": ["run", "lint"], "optional": true}]
```

- They come only from the saved settings. Nothing in the project folder, an import or a reply can add one.
- They run in the chosen folder, without a shell, on the Hive Mind computer. A test command runs your project's code, including what the AIs just wrote, so add only ones you would run yourself.
- They run only when a reply changed files. Each has the workspace's time limit.
- When a required check fails or is missing, the AI that did the work gets one retry with the end of the output. If it still fails, the reply is marked incomplete and nothing is committed.
- The reply records each command, its exit status, how long it took and the commit it ran against.
- The `hive run` command and the runs API run them once at the end and report a failure, with no retry.

## Usage and handoffs

Usage figures are only the ones a tool reports, each shown with its age; where a tool reports none, none is shown or guessed. AIs signed in to the same tool and account are marked as sharing an allowance. Your limits under **AIs → Usage limits** pause an AI and pass its work to the next one.

When a reported window has 6% or less left, the chat shows a warning with **Export handoff…**. The same action is in every chat's right-click menu and works whatever the usage figures say: it asks no AI. It saves a Markdown file with the recent conversation, any unfinished reply's reports and, for the server operator, the folder, branch, uncommitted files, worker checkouts, checks and usage. It can hold anything typed into that chat, so read it before sharing it.

## Pausing, resuming and follow-ups

- **Pause after this part** lets the current design, build or review part finish and starts nothing more. The reply is marked incomplete and nothing is committed. **Stop** ends it at once.
- After an incomplete or interrupted reply, the chat keeps the reports, the commit the folder was on and any worker checkouts. Send "continue", or the same message again, and the AIs are told what was recorded, where the folder is now, and to check before repeating anything. Under an incomplete reply, **Retry …'s part** writes a request for one assignment into the message box for you to send.
- Press Enter while a reply is being written to queue one follow-up. It is sent by itself only when that reply finishes completely; otherwise it waits for you. It is not kept if you close the app, and it carries words only.
- Right-click the empty space under your chats for **Summary of the last day…**, a file listing what each recent chat ended with and, for the server operator, the state of the folder.
