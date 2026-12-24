# Wave portal final: web-portal/

- Wave size: 220 files, 37,586 lines (TypeScript, `globals.css` (1,021) and 3 config files under `web-portal/`); 17,467 test lines in 109 test files.
- Size rule: lines re-counted from exact ranges; doc comments of the code included. A/A-owner/C: what need not be ported. B: only the copy that goes. D: size of the feature, which is ported. No line is in two entries (checked by script). Test lines count only cases that exercise that code alone.
- Not code, so reported in their own units and counted as 0 lines: translations 12,090 JSON lines in 8 languages, of which 1,024 entries are unread (P-20); unused assets 12 files, 236,552 bytes (P-21).
- Result: 25 confirmed, 2 refuted. P-02, P-09 and P-26 were split (P-27, P-28, P-29).
- Coverage: the finder screened the largest files (`useSetupWizard`, `GraphCanvas`, `useWebSocket`, `use-api`, `canvas-persistence`, `ProvidersStep`) by search, not by full reading, so class C is a lower bound. Nothing was run in a browser.
- Paths are under `web-portal/src/` unless they start with `src/`, `web-portal/`, `public/` or `docs/`.

The table includes the entries added after review (end of file); the counts in the lines above it do not.

| Class (confirmed) | Entries | Product lines | Test lines |
|---|---|---|---|
| A | 8 | 1036 | 187 |
| A-owner | 7 | 435 | 294 |
| B | 4 | 250 | 24 |
| C | 3 | 775 | 51 |
| D | 4 | 6026 | 2911 |

Not ported (A, A-owner, B, C): 2496 lines, 6.6% of the wave. A-owner lines are ported after all if the owner chooses to wire them.

### P-01 · C · second graph layout engine in a web worker whose positions nobody reads
- What: `pages/vaults/graph/useForceSimulation.ts` (344), `force-simulation.worker.ts` (326), `force-simulation-types.ts:34-58`, `GraphCanvas.tsx:26,378-390,736,1116,1127,1138,1211`. `SimConfig`/`DEFAULT_SIM_CONFIG` stay (GraphCanvas uses them).
- Product lines: 714
- Test lines: 35
- Proof: `grep -n "simulation\." web-portal/src/pages/vaults/graph/GraphCanvas.tsx` -> only `reheat`, `running`, `version`; `grep -rn "getPosition\|fixNode" web-portal/src/pages` -> no reader outside the hook; `GraphCanvas.tsx:350-364` -> `nodes`/`links` come from a `useMemo` that does not depend on the simulation, so a worker tick changes no minimap input (`GraphMinimap.tsx:239`)
- Note: The on-screen layout is done by ForceGraph2D. The code comment "we feed live positions to the minimap" is wrong. The "collide" slider and presets feed only the worker (`GraphCanvas.tsx:413-425` passes link distance and charge, not collide), so that slider already has no visible effect: the port should drop it or connect it.
- Verdict: confirmed — proof holds from the code; not run in a browser. The WEB-4 test guards against the worker itself failing to start, so it goes with the worker. Size corrected from 730.

### P-02 · A-owner · canvas editing actions never wired: card editor, front/back, grid snap, delete a connection
- What: `components/canvas/editable-card.tsx` (226); `stores/canvas-store.ts` `editingShapeId`, `setEditingShape`, `bringToFront`, `sendToBack`, `gridSnap`, `toggleGridSnap`, `removeConnections` (44); `canvas-toolbar.tsx:41-42,137-149`; `canvas-context-menu.tsx` options `danger`, `disabled`, `divider` (8)
- Product lines: 293
- Test lines: 64
- Proof: `grep -rn "EditableCard\|editable-card" web-portal/src` -> only the file itself; `grep -rnE "setEditingShape|bringToFront|sendToBack|removeConnections|snapToGrid" web-portal/src --include=*.ts* | grep -v test` -> canvas-store and one comment (`use-canvas-bridge.ts:147`); `CanvasWorkspace.tsx:438-469` -> the only menu has two actions, neither sets those options
- Note: Cards added by hand cannot be edited, and a drawn connection cannot be deleted on its own. The canvas redesign document (docs/superpowers/specs/2026-04-08-canvas-redevelopment-design.md:113) planned double-click editing.
- Verdict: confirmed — shrunk from 324: the old connection-drawing actions were split off as P-27 because they were replaced, not forgotten.

### P-27 · A · old connection-drawing actions replaced by ReactFlow
- What: `stores/canvas-store.ts` `connectingFromId`, `startConnecting`, `finishConnecting`, `cancelConnecting` (:51,87-90,134,443,457-484)
- Product lines: 35
- Test lines: 47
- Proof: `grep -rnE "startConnecting|finishConnecting|cancelConnecting|connectingFromId" web-portal/src --include=*.ts* | grep -v test` -> canvas-store only; `CanvasWorkspace.tsx:408-417` -> connections are now made in ReactFlow's `onConnect`
- Note: Split from P-02.
- Verdict: confirmed — no caller, and the job is done elsewhere.

### P-03 · A · UI components and stubs nothing imports
- What: `components/ui/dock.tsx` (154), `expandable-chat.tsx` (153), `table.tsx` (85), `animated-list.tsx` (77), `pulsating-button.tsx` (46), `Toast.tsx` (3), `hooks/useSidebar.ts` (1)
- Product lines: 519
- Test lines: 10
- Proof: `grep -rnE "(dock|expandable-chat|/table|animated-list|pulsating-button|useSidebar|/Toast)['\"]" web-portal/src` -> only `Toast.test.tsx`
- Note: Toasts are shown by Sonner.
- Verdict: confirmed — no import of any kind; sizes match.

### P-04 · B · settings "Persona" section repeats the Personality page
- What: `pages/settings/PersonaSection.tsx` (139)
- Product lines: 139
- Test lines: 0
- Proof: both files call `usePersonality(profileId)` and POST `/api/personality/switch` with `{profile, chatId}`; `PersonalityPage.tsx` also lists profiles and channel overrides, and creates and deletes profiles
- Note: Same data and same request. Differences: layout, wording, and error display (toast in the section, inline text on the page). Both are reachable today, so removing the section removes a visible tab; its menu entry can link to the page (the entry is not counted).
- Verdict: confirmed — the overlap is complete, but the owner should know a tab changes.

### P-05 · A · hand-written message types nothing uses
- What: `types/messages.ts:118-204` (outgoing and verifier message types, `OutgoingMessage`; 87), `hooks/use-dashboard-socket.ts:14-49` (`Monitor*Message`, `WorkspaceModeSuggestMessage`, `WorkspaceMessage`; 36)
- Product lines: 123
- Test lines: 0
- Proof: for each exported name: `grep -rnw <name> web-portal/src --include=*.ts*` -> declaration only; the three `Verify*` unions with the same names are declared again in `stores/monitor-store.ts:78-80`, and that copy is the one in use
- Note: The incoming types and `Attachment`, `ChatMessage` and others in the same file are used and stay.
- Verdict: confirmed — types only; nothing at run time depends on them.

### P-06 · A · small dead declarations (grouped)
- What: `hooks/use-api.ts` `usePersonalityProfiles`, `PersonalityProfilesResponse`, `useTriggersDetailed`, `TriggersListResponse`; `config/status-styles.ts` `SEVERITY_BADGE`; `office/retro/officeModel.ts` `CAMERA_TARGET`; `pages/vaults/constants.ts` `FORCE_LAYOUT_NODE_CAP`; `DialogTrigger`, `DialogClose`, `SheetTrigger`, `SheetClose`; `utils/api.ts` `settledValue`, `firstSettledError`; `normalizeCanvasConnection`; `nodeChangeToStoreUpdate`; `shouldRefetchIdentityScopedSettings`; `selectRootSwitcher`; `lib/fuzzy.ts` `fuzzyScore`; `CanvasSaveScheduler` getter `generation`; `stores/vault-store.ts` `getVaultViewport`, `toggleCommandPalette`, viewport `selectedNodeId`; `stores/code-store.ts` `clearPendingDecision`; `office/office-stations.ts` field `position` (13 values); `useSetupWizard` returned `goToStep`, `validateCurrentStep`
- Product lines: 173
- Test lines: 116
- Proof: `grep -rnw <name> web-portal/src --include=*.ts* | grep -v test` for each name -> declaration only (`selectedNodeId`: written at `GraphCanvas.tsx:466` and checked on load, never used)
- Note: The function `validateCurrentStep` stays (`nextStep` uses it). `buildRootGroups` is live, so the three `selectRootSwitcher` tests (30 lines) should be pointed at it, not deleted; they are not counted. `shouldRefetchIdentityScopedSettings` is not a lost check: the settings queries carry the identity in their query key (`use-api.ts:635-685`), so a change of identity reloads them by itself. `FORCE_LAYOUT_NODE_CAP` guarded a layout that ran on the main thread; that whole layout was removed in b699a1a9, so the cap has nothing left to guard (the graph now shown has no node cap of its own). No test uses station `position` as a layout check beyond "values are distinct".
- Verdict: confirmed — shrunk from 182: `globalDailyBudgetKnown` stays, because tests use it to check that an unknown budget is recognised.

### P-07 · A-owner · handlers for canvas change messages no server code sends
- What: `hooks/use-dashboard-socket.ts:255-280,311-313`; `pendingViewport` pipeline in `stores/canvas-store.ts` (9) and `CanvasWorkspace.tsx:87,100,198-201`
- Product lines: 44
- Test lines: 73
- Proof: `grep -rnE "canvas:(shapes_update|shapes_remove|viewport|arrange)" src --include=*.ts` -> event types and the forward list in `monitor-bridge.ts` only; the bus emits with a computed name are `orchestrator-goal-decomposition.ts:85` (two dag events) and `bootstrap.ts:2471` (commands from the browser, each a fixed name in `channel.ts`); neither can produce these; `grep -rn "viewport" src/supervisor src/tasks src/agents/orchestrator*.ts` -> nothing, so `canvas:agent_draw` never carries one
- Note: A saved browser state may still hold `pendingViewport`; ignore it. `shapes_add` (`orchestrator.ts:6187`) and `agent_draw` are live, and so are the update/remove store actions that `agent_draw` uses.
- Verdict: confirmed — no emitter found, including computed names.

### P-08 · A-owner · code annotations, changed-line marks and terminal clear: never fed
- What: `hooks/use-dashboard-socket.ts:407,426-444`; `stores/code-store.ts` `Annotation`, `annotations`, `addAnnotation`, `clearAnnotations`, `clearTerminal`, `diffContent` (19); `components/code/CodeViewer.tsx:8,106` `changedLines`
- Product lines: 40
- Test lines: 88
- Proof: `grep -rnE "code:(annotation|terminal_clear)" src --include=*.ts | grep -v test` -> types and forward list only; `grep -rn "annotations\|diffContent" web-portal/src/components` -> nothing; `CodeEditor.tsx:143` -> the only `<CodeViewer>` does not pass `changedLines`
- Note: `diffContent` is written and never shown (the diff view uses the original and modified text).
- Verdict: confirmed — sizes corrected (46/102 claimed).

### P-09 · A · leftover message handlers: `notification` and `monitor:clear`
- What: `hooks/use-dashboard-socket.ts:201-204` (`monitor:clear`), `:592-608` and `:637` (`notification`)
- Product lines: 22
- Test lines: 14
- Proof: `grep -rn "\"notification\"" src --include=*.ts` -> a type in the separate dashboard socket and a log label in `agent-core.ts:368` (`sendToOperator` sends plain text); the portal's own socket never gets such a message; budget warnings arrive as `budget:warning`/`budget:exceeded` (`learning-workspace-bridge.ts:59-71`), handled at `:554-568`; `supervisor-brain.ts:370` -> `monitor:clear` is deliberately not sent
- Note: The rule behind `monitor:clear` (never wipe the whole board at the start of a run) is guarded by a server test and stays.
- Verdict: confirmed — `supervisor:escalation` split off as P-28.

### P-28 · A-owner · provider-switch alert has a display but no sender
- What: `hooks/use-dashboard-socket.ts:501-508` (`supervisor:escalation`)
- Product lines: 8
- Test lines: 0
- Proof: `grep -rn "supervisor:escalation" src --include=*.ts | grep -v test` -> types, forward list and replay list only
- Note: Split from P-09. `SupervisorPanel.tsx:43` would show it.
- Verdict: confirmed — no emitter.

### P-10 · A-owner · secondary side panel: a shortcut with nothing to show
- What: `components/workspace/PanelLayout.tsx:9,13,23-30`; `stores/workspace-store.ts` `secondaryVisible`, `toggleSecondary`, `panelSizes`, `setPanelSizes` (13); `AppLayout.tsx:165`; `use-keyboard-shortcuts.ts:14,41-46`; `ShortcutsHelp.tsx:18`
- Product lines: 32
- Test lines: 61
- Proof: `grep -rn "<PanelLayout" web-portal/src --include=*.tsx | grep -v test` -> `AppLayout.tsx:176` passes `primary` only; `grep -rn "setPanelSizes" web-portal/src | grep -v test` -> store only
- Note: Ctrl/Cmd+\ is in the help dialog.
- Verdict: confirmed — sizes corrected (35/20 claimed).

### P-11 · A-owner · vault file tree: "Reveal in graph" filter and "Rename"
- What: `stores/vault-store.ts` `search`, `fileFilter`, `setGraphSearch`, `setGraphFileFilter` (8); `FileTreeSidebar.tsx:293,346,449-456`
- Product lines: 18
- Test lines: 8
- Proof: `grep -rn "graphFilters" web-portal/src/pages web-portal/src/components` -> GraphCanvas reads `kinds` only; `grep -rn "fileFilter\|graphFilters\.search" web-portal/src` -> `vault-store.ts` and its test only; `git log --oneline -G"filters.fileFilter" -- web-portal/src` -> the filter worked from 94a1bc6d until the redesign 10f100df removed its reader
- Note: The two filter values are saved in the browser; ignore old ones.
- Verdict: confirmed — shrunk from 30: the drag and drop handlers stay, because their `preventDefault` stops the browser from leaving the portal when a file is dropped there.

### P-12 · A · portal sends canvas snapshots nothing reads
- What: `components/canvas/CanvasWorkspace.tsx:31,120,161,378-394`
- Product lines: 20
- Test lines: 0
- Proof: `grep -rn "canvas:user_shapes" src --include=*.ts` -> `channels/web/channel.ts:2873-2885` puts it on the workspace bus; `grep -rnE "(workspaceBus|bus)\??\.on\(" src --include=*.ts | grep -v test` -> three places, none for this event (`workspace-runtime-bridge.ts:258-266`, `server.ts:482`, `monitor-bridge.ts:337`)
- Note: The canvas is saved separately through `/api/canvas/:session`. If the agent was meant to see user cards, treat it as A-owner.
- Verdict: confirmed — no listener.

### P-13 · C · office lighting that the served page can never load
- What: `office/retro/RetroOfficeScene.tsx:48-66` (`OptionalBoundary`), `:455-462` (`<Environment preset="city">`)
- Product lines: 27
- Test lines: 0
- Proof: `src/channels/web/channel.ts:1711` -> `connect-src 'self' ...` in the headers of every portal response; the preset loads its file from an outside address
- Note: The boundary was added for a real crash (8d2b76f1), but this lighting is its only child, so both go together. Only the development server would show the lighting.
- Verdict: confirmed — the boundary has no other use.

### P-14 · C · component options no caller sets
- What: `VaultEmptyState.tsx` `icon`, `className` (10); `GraphMinimap.tsx` `className`, `width`, `height` (7); `FileTree.tsx` `baseUrl` (5); `useVaultFetch.ts` `enabled` (9); `useVirtualScroll.ts` `overscan` (2); `useGraphSearch.ts` `maxResults` (1)
- Product lines: 34
- Test lines: 16
- Proof: `grep -rn -A8 "<VaultEmptyState\|<GraphMinimap\|<FileTree" web-portal/src --include=*.tsx | grep -v test`, and the callers of the three hooks -> none passes them (`overscan` in `ChatView.tsx` belongs to another library)
- Note: The default values stay as constants.
- Verdict: confirmed — shrunk from 45: `onRetry` and `retryLabel` ARE used (`VaultSearchTab.tsx:92`) and stay.

### P-15 · B · extra copies of "time ago" and fuzzy match
- What: `pages/settings/RoutingSection.tsx:19-24` `timeAgo`, `pages/settings/AgentsSection.tsx:6-14` `relativeTime` (kept: `utils/format.ts`); `lib/fuzzy.ts:1-6,10-26` `fuzzyMatch` (kept: `pages/vaults/graph/search-utils.ts`)
- Product lines: 38
- Test lines: 24
- Proof: `grep -rnE "function (timeAgo|relativeTime|formatTimeAgo|formatRelativeI18n|fuzzyMatch)\b" web-portal/src`
- Note: The copies differ: `timeAgo` shows seconds, has no days and is English only; `relativeTime` says "just now" and has its own translation keys; `lib/fuzzy` returns yes/no and accepts an empty query, the other returns a score, refuses queries over 64 characters and cuts targets at 256.
- Verdict: confirmed — `estimateCost` (`DashboardView.tsx:15-19`) was removed from this entry: the metrics answer carries no cost, so it is not a removable copy. It uses fixed prices ($3/$15 per million tokens) for every provider, so its figure is only a rough guess; better to show the server's own cost.

### P-16 · B · repeated screen blocks
- What: `components/layout/Sidebar.tsx:116-126` (= `:86-96`); `office/retro/RetroOfficeScene.tsx:332-341` (= `:322-331`); `Section` in `VerificationEditor.tsx:57-68` (= `TaskInspectModal.tsx:57-66`)
- Product lines: 33
- Test lines: 0
- Proof: compare the line ranges
- Note: Equal, except: the sidebar copy lacks a "coming soon" line, the arms are mirrored, and one `Section` takes a `className`.
- Verdict: confirmed — size of the copies re-counted (35 claimed).

### P-17 · A · unused CSS rules and animations
- What: `styles/globals.css`: keyframes `bounce-dot`, `dialog-in`, `glow-pulse-box`, `card-lift` (:152-155,177-180,238-246); rules `.settings-toggle-knob` (:368-380), `.setup-btn` (:505-539), `.sidebar-item-active` (:541-552), `.sidebar-mobile-overlay` (:554-571), `.provider-card-setup`/`.provider-option-setup` (:581-617), `.channel-option-setup` (:619-624), `.mcp-install-actions` (:876), `.metric-grid-responsive` (:884-886,895-897)
- Product lines: 144
- Test lines: 0
- Proof: `grep -rnE "setup-btn|provider-(card|option)-setup|channel-(option|card)-setup|sidebar-mobile-overlay|sidebar-item-active|settings-toggle-knob|mcp-install-actions|metric-grid-responsive|bounce-dot|dialog-in|glow-pulse-box|card-lift" web-portal/src web-portal/index.html | grep -v globals.css` -> nothing; inside globals.css no rule uses the four animations; no class name is built from parts with these prefixes
- Note: These are CSS lines, inside the wave's line total.
- Verdict: confirmed — partner selectors are dead too; re-counted from 133.

### P-20 · A-owner · translations nothing reads (128 keys in each of 8 languages)
- What: `i18n/locales/*/`: 128 leaf keys per language (of 1,392 in English), 1,024 JSON entries in all: `canvas:cards.*`, `canvas:contextMenu`/`connecting`/`controls`/`panel`, `monitor:status.*`, `setup:welcome.*`, `setup:directory.projectPath.*`, `vault:*` leftovers
- Product lines: 0
- Test lines: 0
- Proof: a script listing English keys with no quoted use in non-test code and no template prefix -> 128; the same 128 exist in all 8 languages; `grep -rnoE "t\(\`[^\`]*\`" web-portal/src` -> every computed key has a prefix that matches none of the 128
- Note: UNIT: JSON entries (one line each), not product code lines; counted as 0 here. Card texts and the setup welcome step were meant to be translated; the rest are leftovers.
- Verdict: confirmed — spot-checked computed keys; count reproduced.

### P-21 · A · old office 3D models and two icons
- What: `web-portal/public/models/office/` (9 .glb files and CREDITS.md), `public/icons.svg`, `public/favicon.svg`
- Product lines: 0
- Test lines: 0
- Proof: `grep -rnE "models/office|icons\.svg|favicon\.svg" . --exclude-dir=node_modules --exclude-dir=dist --exclude-dir=.git` -> nothing; the scene loads `/office-assets/models/furniture` (`officeModel.ts:95`)
- Note: UNIT: files and bytes (12 files, 236,552 bytes); 0 code lines.
- Verdict: confirmed — the current office uses the other folder.

### P-22 · D · 3D office page
- What: `office/retro/officeModel.ts`, `RetroOfficeScene.tsx`, `office/office-stations.ts`, `office/webgl.ts`, `pages/OfficePage.tsx` (1,554 in all, less P-06, P-13 and P-16)
- Product lines: 1501
- Test lines: 507
- Proof: `grep -rln "@react-three\|from 'three'" web-portal/src` -> `RetroOfficeScene.tsx` only
- Note: It does show live tasks and sessions, but the Monitor shows them in more detail. Not counted: 17 model files in `public/office-assets` and the three.js libraries used only here.
- Verdict: confirmed — reachable at `/admin/office`; it is ported unless the owner drops it.

### P-23 · D · decorative effects
- What: `components/ui/cool-mode.tsx` (320), `typing-animation.tsx` (238), `sparkles-text.tsx` (148), `border-beam.tsx` (106), `shimmer-button.tsx` (96), `blur-fade.tsx` (92), `number-ticker.tsx` (72)
- Product lines: 1072
- Test lines: 74
- Proof: `grep -rnE "ui/(cool-mode|sparkles-text|border-beam|blur-fade|number-ticker|shimmer-button|typing-animation)" web-portal/src | grep -v test` -> one or two users each
- Note: The shimmer button is the chat's send button and the typing animation is the "typing" sign: the function stays, the effect can be a few lines of CSS.
- Verdict: confirmed — all reachable.

### P-24 · D · seven non-English portal languages
- What: `i18n/locales/{de,es,fr,ja,ko,tr,zh}/*.json`
- Product lines: 0
- Test lines: 0
- Proof: `web-portal/src/i18n/index.ts` -> all eight are offered to the user and kept in step with the server's language setting
- Note: UNIT: 10,600 JSON lines (9,704 without P-20), not code; the files are copied unchanged into a port.
- Verdict: refuted — not of little value: a chosen, working feature, and data rather than code.

### P-25 · D · canvas board
- What: `components/canvas/*`, `stores/canvas-store.ts`, `hooks/use-canvas-*.ts` (3,512 in all, less P-02, P-06, P-07, P-12 and P-27)
- Product lines: 3109
- Test lines: 2330
- Proof: `grep -rn "canvas:agent_draw\|canvas:shapes_add" src --include=*.ts` -> supervisor plan cards, `tasks/background-executor.ts` task cards, and `orchestrator.ts:6187`
- Note: If the board stays, its save-conflict and lost-work protection (`canvas-persistence.ts`, 693 lines) stays too: it answers real faults.
- Verdict: confirmed — reachable and fed; whether it is worth its size is the owner's choice.

### P-26 · D · vault graph minimap
- What: `pages/vaults/graph/GraphMinimap.tsx` (351, less P-14)
- Product lines: 344
- Test lines: 0
- Proof: imported by `GraphCanvas.tsx:22` only
- Note: Its dots and bounds are not redrawn as the layout moves, only when the view, selection or data changes.
- Verdict: confirmed — shrunk from 800: the keyboard and screen-reader parts were split off as P-29.

### P-29 · D · keyboard and screen-reader access to the vault graph
- What: `GraphA11yOverlay.tsx` (228), `useGraphKeyboard.ts` (224)
- Product lines: 452
- Test lines: 0
- Proof: `GraphCanvas.tsx:674-680,758-768` -> both are used, and Escape, Ctrl+K and "/" go only through this hook
- Note: Split from P-26.
- Verdict: refuted — the graph is a drawn picture, so this is its only accessible form.

## Added after review: duplicates in large files (judged once, by one agent)

These entries are not in the totals at the top of this file.
The three reported pairs are one case.


### P-X1 · B · Colours and hover handling pasted into five graph buttons
- What: `pages/vaults/graph/GraphCanvas.tsx:823-831` (save as PNG), `:842-854` (settings), `:1253-1261` (zoom in), `:1271-1279` (fit); kept: `:1235-1243` (zoom out)
- Product lines: 40
- Test lines: 0
- Proof: `grep -n "currentTarget.style" web-portal/src/pages/vaults/graph/GraphCanvas.tsx` -> the same two handlers five times.
- Note: Equal values in all five; the settings button only breaks the lines differently. Size classes, labels and actions differ and are not counted. One small button component is enough.
- Verdict: confirmed — three blocks compared by diff, the fourth by reading. The settings button was not in the report but is the same block.
