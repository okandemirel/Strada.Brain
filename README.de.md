<p align="center">
  <img src="icon/strada-brain-icon.png" alt="Strada.Brain-Logo" width="200"/>
</p>

<h1 align="center">Strada.Brain</h1>

<p align="center">
  <strong>KI-gesteuerter Entwicklungs-Agent fuer Unity 6 / Strada.Core-Projekte</strong><br/>
  <em>Nur Unity-6-Projekte (&ge; 6000.0.0f1) &mdash; die aktive Unity-Oberflaeche (Console-Reads, Unity-Builds, Playthrough-Verdicts) braucht Strada.MCP und einen Unity-Editor auf der ausfuehrenden Maschine. Siehe <a href="README.md#supported-project-matrix">Supported project matrix</a>; <code>strada doctor</code> prueft jede Zeile und benennt, was fehlt.</em><br/>
  Ein autonomer Coding-Agent, der sich mit einem Web-Dashboard, Telegram, Discord, Slack oder Ihrem Terminal verbindet &mdash; Ihre Codebasis liest, Code schreibt, Builds ausfuehrt, Fehler automatisch behebt und aus seinen Fehlern lernt &mdash; und mit einer 24/7-Daemon-Schleife autonom arbeitet. Jetzt mit Multi-Agent-Orchestrierung, Aufgabendelegation, Ged&auml;chtniskonsolidierung, einem Deployment-Subsystem mit Genehmigungsgates, Medienfreigabe mit LLM-Vision-Unterstuetzung, einem konfigurierbaren Persoenlichkeitssystem ueber SOUL.md, control-plane clarification review, intelligentem Multi-Provider-Routing mit aufgabenbewusstem dynamischem Wechsel, konfidenzbasierter Konsensverifizierung, einem autonomen Agent Core mit OODA-Reasoning-Loop und Strada.MCP-Integration.
</p>

> Uebersetzungshinweis: Fuer aktuelles Laufzeitverhalten, Umgebungsvariablen-Defaults und Sicherheitssemantik ist [README.md](README.md) die kanonische Quelle. Diese Datei ist eine Uebersetzung davon.

<p align="center">
  <img src="https://img.shields.io/badge/TypeScript-5.7-blue?style=flat-square&logo=typescript" alt="TypeScript">
  <img src="https://img.shields.io/badge/Node.js-%3E%3D20-green?style=flat-square&logo=node.js" alt="Node.js">
  <img src="https://img.shields.io/badge/tests-4527%2B-brightgreen?style=flat-square" alt="Tests">
  <img src="https://img.shields.io/badge/license-MIT-blue?style=flat-square" alt="Lizenz">
</p>

<p align="center">
  <a href="README.md">English</a> |
  <a href="README.tr.md">T&uuml;rk&ccedil;e</a> |
  <a href="README.zh.md">&#20013;&#25991;</a> |
  <a href="README.ja.md">&#26085;&#26412;&#35486;</a> |
  <a href="README.ko.md">&#54620;&#44397;&#50612;</a> |
  <strong>Deutsch</strong> |
  <a href="README.es.md">Espa&ntilde;ol</a> |
  <a href="README.fr.md">Fran&ccedil;ais</a>
</p>

---

## Was ist das?

Strada.Brain ist ein KI-Agent, mit dem Sie ueber einen Chat-Kanal kommunizieren. Sie beschreiben, was Sie moechten -- "erstelle ein neues ECS-System fuer Spielerbewegung" oder "finde alle Komponenten, die Health verwenden" -- und der Agent liest Ihr C#-Projekt, schreibt den Code, fuehrt `dotnet build` aus, behebt Fehler automatisch und sendet Ihnen das Ergebnis.

Er verfuegt ueber persistenten Speicher auf Basis von SQLite + HNSW-Vektoren, lernt aus vergangenen Fehlern mittels hybrider gewichteter Konfidenzbewertung, zerlegt komplexe Ziele in parallele DAG-Ausfuehrung, synthetisiert automatisch mehrstufige Tool-Ketten mit Saga-Rollback und kann als 24/7-Daemon mit proaktiven Ausloesern betrieben werden. Er unterstuetzt Multi-Agent-Orchestrierung mit kanalbasierter Sitzungsisolation, hierarchische Aufgabendelegation ueber Agenten-Stufen, automatische Gedaechtniskonsolidierung, ein Deployment-Subsystem mit Human-in-the-Loop-Genehmigungsgates und Circuit-Breaker-Schutz sowie ein modernes Glasmorphismus-Webportal mit Magic UI-Komponenten (shadcn/ui + 21st.dev) mit animierten Metriken, Unschaerfe-Uebergaengen und einem persistenten Benachrichtigungscenter.

Neu in dieser Version: Strada.Brain verfuegt jetzt ueber einen **Agent Core** -- eine autonome OODA-Reasoning-Engine, die die Umgebung beobachtet (Dateiaenderungen, Git-Status, Build-Ergebnisse), mittels gelernter Muster ueber Prioritaeten urteilt und proaktiv handelt. Das **Multi-Provider-Routing**-System waehlt dynamisch den besten KI-Anbieter fuer jeden Aufgabentyp (Planung, Code-Generierung, Debugging, Review) mit konfigurierbaren Presets (budget/balanced/performance). Ein **konfidenzbasiertes Konsenssystem** konsultiert automatisch einen zweiten Anbieter, wenn die Konfidenz des Agenten niedrig ist, und verhindert so Fehler bei kritischen Operationen. Alle Features degradieren graceful -- mit einem einzigen Anbieter funktioniert das System identisch wie zuvor ohne jeglichen Overhead.

**Dies ist keine Bibliothek und keine API.** Es ist eine eigenstaendige Anwendung, die Sie ausfuehren. Sie verbindet sich mit Ihrer Chat-Plattform, liest Ihr Unity-Projekt von der Festplatte und arbeitet autonom innerhalb der von Ihnen konfigurierten Grenzen.

---

## Schnellstart

### Voraussetzungen

- **Node.js 20.19+** (oder **22.12+**) — falls Node.js nicht installiert ist, bietet der Launcher an, automatisch eine portable Kopie herunterzuladen (nur Windows, einmaliger Download von ca. 30 MB, gespeichert in `%LOCALAPPDATA%\Strada\node`). Sie koennen auch mit `STRADA_NODE_PATH` auf ein eigenes Binary verweisen.
- Mindestens eine unterstuetzte AI-Provider-Credential (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY` usw.), ein Claude-Subscription-Token (`ANTHROPIC_AUTH_MODE=claude-subscription` + `ANTHROPIC_AUTH_TOKEN`), eine OpenAI ChatGPT/Codex-Subscription-Session (`OPENAI_AUTH_MODE=chatgpt-subscription`) oder eine reine `ollama`-`PROVIDER_CHAIN`
- Ein **Unity-Projekt** (der Pfad, den Sie dem Agenten geben). Fuer volle Strada-spezifische Hilfe wird Strada.Core empfohlen.

### 1. Installation

```bash
# Aus dem Quellcode klonen (derzeit der kanonische Installationsweg)
git clone https://github.com/okandemirel/Strada.Brain.git Strada.Brain

# Kein `cd` noetig: den Checkout direkt aus dem Elternordner verwenden
./Strada.Brain/strada install-command
./Strada.Brain/strada setup

# Optional fuer kuerzere Befehle
cd Strada.Brain
```

```powershell
# Windows PowerShell Source-Checkout
git clone https://github.com/okandemirel/Strada.Brain.git Strada.Brain
.\Strada.Brain\strada.ps1 install-command
.\Strada.Brain\strada.ps1 setup
```

> **Windows-Hinweis**: Falls PowerShell `.\strada.ps1` mit einem Ausfuehrungsrichtlinienfehler blockiert, verwenden Sie stattdessen `strada.cmd` (funktioniert in CMD und PowerShell ohne Richtlinien-Aenderung):
> ```
> .\Strada.Brain\strada.cmd install-command
> .\Strada.Brain\strada.cmd setup
> ```
> Oder erlauben Sie lokale Skripte: `Set-ExecutionPolicy -ExecutionPolicy RemoteSigned -Scope CurrentUser`
>
> Falls `SyntaxError: Unexpected identifier 'pipefail'` erscheint, haben Sie `node strada` ausgefuehrt, was den Bash-Launcher als JavaScript zu parsen versucht. Verwenden Sie stattdessen `.\strada.cmd`, `.\strada.ps1` oder `node strada.js`.

Fuehren Sie alle `npm` Befehle im Repository-Root aus, also in dem Ordner mit `package.json`. Wenn Sie einen Fehler wie `ENOENT ... /Strada/package.json` sehen, sind Sie eine Ebene zu hoch; wechseln Sie zuerst nach `Strada.Brain` oder fuehren Sie den Befehl als `cd Strada.Brain && ...` aus.

`./strada` ist der kanonische Launcher fuer den Source-Checkout. Beim ersten Start bereitet er den Checkout automatisch vor, sodass der normale Setup-Weg kein `npm link` mehr braucht.

> **Kein Node.js? Kein Problem.** Unter Windows bietet der Launcher (`strada.cmd` / `strada.ps1`) an, automatisch eine portable Version von Node.js herunterzuladen, wenn `node` nicht im System-PATH gefunden wird. Die portable Laufzeit wird in `%LOCALAPPDATA%\Strada\node` gespeichert und ausschliesslich von Strada verwendet -- sie aendert weder Ihren System-PATH noch beeinflusst sie andere Tools. Sie koennen die Eingabeaufforderung ueberspringen und Node.js selbst von <https://nodejs.org> installieren oder mit `set STRADA_NODE_PATH=C:\path\to\node.exe` auf ein vorhandenes Binary verweisen.

Wenn Sie `./strada install-command` ueberspringen, verwenden Sie den Checkout weiter ueber `./Strada.Brain/strada ...` aus dem Elternordner oder `./strada ...` im Repository-Root. Nach der Installation funktioniert `strada ...` von ueberall.

`./strada install-command` aktualisiert auch Ihr Shell-Profil automatisch, damit neue Terminals `strada` ohne manuelle PATH-Aenderung finden.
Unter Windows verwenden Sie `.\strada.ps1` aus dem Checkout. `install-command` schreibt `strada.cmd` und `strada.ps1` nach `%LOCALAPPDATA%\Strada\bin` und aktualisiert den Benutzer-PATH.

Wenn Sie den benutzerlokalen Befehl spaeter entfernen moechten, fuehren Sie `strada uninstall` aus (oder `./strada uninstall` / `.\strada.ps1 uninstall` direkt aus dem Checkout). Mit `--purge-config` entfernt Strada zusaetzlich Runtime-Dateien unter dem aktiven Runtime-Root wie `.env`, `.strada-memory` und Logs, in einem Source-Checkout ausserdem erzeugte Artefakte wie `node_modules/`, `dist/`, `web-portal/node_modules` und `web-portal/dist`. Jeder Pfad wird vor dem Loeschen aufgelistet. In einem Source-Checkout fragt Strada vorher nach (`--force` ueberspringt die Frage) und loescht nie etwas, das git verfolgt (etwa die `HEARTBEAT.md` des Checkouts), git-eigene Metadaten oder einen Ordner, auf den Ihre `.env` ausserhalb von Stradas Standardort zeigt. Kann git nicht sagen, was es verfolgt (git fehlt, die Xcode-Lizenz ist nicht akzeptiert, git vertraut dem Repository nicht), wird nichts geloescht, die Begruendung von git ausgegeben und der Befehl endet mit einem Fehlercode. Wurde nichts geloescht, nennt Strada den Befehl zum erneuten Ausfuehren ueber den Launcher des Checkouts, denn der bare `strada`-Befehl ist dann bereits entfernt. Das Repository-Checkout selbst wird dabei niemals automatisch geloescht.

`strada-brain` ist derzeit nicht in der öffentlichen npm-Registry veröffentlicht. Deshalb liefert `npm install -g strada-brain` aktuell `E404`. Bis es eine Registry-Veröffentlichung gibt, nutze bitte den obigen Source-Checkout-Weg.

Wenn Strada aus einer paketierten npm-/Tarball-Version installiert wird, liegt die Laufzeitkonfiguration standardmaessig unter `~/.strada` (macOS/Linux) bzw. `%LOCALAPPDATA%\Strada` (Windows) statt im aktuellen Arbeitsverzeichnis. Mit `STRADA_HOME=/eigener/pfad` koennen Sie ein anderes App-Home erzwingen.

### 2. Setup

```bash
# Interaktiver Setup-Assistent (Terminal oder Web-Browser)
./strada setup

# Den Auswahlschritt ueberspringen und direkt die gewuenschte Setup-Oberflaeche starten
./strada setup --web
./strada setup --terminal
```

```powershell
# Windows PowerShell Source-Checkout
.\strada.ps1 setup
.\strada.ps1 setup --web
.\strada.ps1 setup --terminal
```

Wenn `./strada setup --web` eine aeltere Node-Version erkennt, die das volle Portal-Bundle nicht bauen kann, bleibt Web der primaere Weg: Wenn `nvm` verfuegbar ist, kann Strada nach Ihrer Zustimmung eine kompatible Node-Version installieren und direkt zum Web-Setup zurueckkehren; dabei laeuft das gefuehrte Upgrade in einem temporaeren sauberen HOME, damit inkompatible npm-Einstellungen wie `prefix` / `globalconfig` `nvm` nicht blockieren. Andernfalls fuehrt es Sie durch den Upgrade/Download-Pfad. Falls Sie das Upgrade ablehnen, fragt Strada explizit, ob Sie stattdessen mit dem Terminal-Setup fortfahren moechten.
Unter Windows bevorzugt derselbe Flow `nvm-windows`, danach `winget`, und faellt erst danach auf den direkten Node-Download zurueck. Der angezeigte Rerun-Befehl ist dann `.\strada.ps1 setup --web`.
Wenn Node 22 bereits in `nvm` installiert ist, verwendet Strada diese Laufzeit erneut, statt sie nochmals herunterzuladen. Der Web-Setup-Flow oeffnet auf der lokalen Root-URL und behaelt dieselbe URL auch beim Handoff an die Haupt-App.
Der erste Browser-Start traegt zusaetzlich ein explizites Setup-Flag, damit selbst ein veralteter gecachter Portal-Tab wieder im Setup-Assistenten landet statt auf einer toten "Not Found"-Seite.
Wenn der erste Web-Handoff mit dem Neustart kollidiert, versucht Strada diesen Start jetzt automatisch erneut. Sobald die Konfiguration gespeichert ist, haelt Strada die Handoff-Seite unter derselben URL offen, bis die Haupt-App bereit ist; Setup also nicht erneut starten.

Der Assistent fragt nach Ihrem Unity-Projektpfad, AI-Anbieter-Zugang, Standard-Kanal und Sprache. `./strada setup` bevorzugt jetzt standardmaessig den **Web-Browser**; waehlen Sie **Terminal** nur dann, wenn Sie den schnelleren Text-Flow bewusst moechten.
Wenn OpenAI im Modus `chatgpt-subscription` verwendet wird, validiert das Setup vor dem Speichern die lokale Codex/ChatGPT-Sitzung. Abgelaufene Sessions werden bereits im Setup und in `strada doctor` gemeldet.
Wenn Claude im Modus `claude-subscription` verwendet wird, erwartet das Setup ein `ANTHROPIC_AUTH_TOKEN`, das nach `claude auth login --claudeai` und `claude setup-token` erzeugt wurde, blendet einen Hinweis ein, dass Anthropic diesen Flow auf Claude Code / Claude.ai beschraenkt dokumentiert, und verlangt vor dem Speichern weiterhin einen erfolgreichen Preflight des gewaehlten Workers.
Nach dem Speichern des Web-Assistenten uebergibt Strada auf derselben URL an die Haupt-App weiter und spielt dabei auch den Onboarding-Turn sowie die erste Autonomy-Auswahl in die erste Chat-Sitzung ein, damit Begruessung und Settings sofort den Wizard-Stand widerspiegeln.
Wenn die erste echte Chat-Nachricht bereits eine technische Aufgabe ist, beginnt Strada jetzt sofort mit der Bearbeitung und reduziert das Onboarding auf hoechstens eine kurze Rueckfrage statt einen kompletten Intake-Dialog zu starten.
Das Terminal-Setup akzeptiert kommagetrennte Provider in einer einzigen Eingabe (z. B. `kimi,deepseek`) fuer Fallback- oder Multi-Agent-Orchestrierung; alternativ koennen Sie Provider auch einzeln interaktiv eingeben. Die Schleife "Einen weiteren hinzufuegen?" erscheint nur, wenn ein einzelner Provider eingegeben wird. Die Embedding-Provider-Wahl bleibt getrennt.
Sobald Sie im Web-Assistenten speichern, uebergibt Strada auf derselben URL an die eigentliche Web-App, damit ein Refresh waehrend des Uebergangs nicht auf einer toten Setup-Seite landet.
Der konfigurierte `UNITY_PROJECT_PATH` ist der authoritative Projekt-Scope fuer Stradas Coding-Arbeit. Wenn im Editor gerade ein anderes Unity-Projekt offen ist, zeigt Strada hoechstens eine Startwarnung wegen des Mismatchs an, wechselt aber nicht stillschweigend vom im Setup gewaehlten Projekt weg.
Frische Setups schreiben jetzt standardmaessig sowohl `MULTI_AGENT_ENABLED=true` als auch `TASK_DELEGATION_ENABLED=true`. Wenn Sie den Legacy-Single-Agent-Pfad wollen, setzen Sie `MULTI_AGENT_ENABLED=false`; Delegation initialisiert nicht, solange Multi-Agent deaktiviert ist.
Wenn RAG aktiviert ist, aber kein nutzbarer Embedding-Provider konfiguriert wurde, laesst der Assistent Sie jetzt bis zum Review-Schritt weitergehen; Speichern bleibt jedoch blockiert, bis Sie einen gueltigen Embedding-Provider waehlen oder RAG deaktivieren.
> **Windows Web-Setup-Fix:** Fruehere Versionen hatten einen Path-Separator-Bug, der die Web-Setup-Seite auf Windows leer erscheinen liess (alle statischen Assets wurden vom Path-Traversal-Guard blockiert). Dies ist jetzt behoben — sowohl `.\strada.ps1 setup --web` als auch das Web-Portal unter `127.0.0.1:3000` funktionieren korrekt auf Windows. Falls Sie zuvor auf Windows auf das Terminal-Setup zurueckgreifen mussten, ist Web-Setup jetzt der empfohlene Weg.

Nach dem ersten erfolgreichen Setup wird `./strada` ohne Subcommand zum smarten Launcher:
- beim ersten Start oeffnet es das Setup automatisch, falls die Config fehlt
- spaeter zeigt es ein Terminal-Panel fuer Web, CLI, Daemon, Setup oder Doctor
Fuehren Sie danach einen Bereitschaftscheck aus, bevor Sie den Agenten starten:

```bash
# Im Source-Checkout
./strada doctor

# Oder nach `./strada install-command`
strada doctor
```

Bei Git-/Source-Installationen behandelt `strada doctor` ein fehlendes `dist/` nicht mehr als Blocker, solange der Source-Launcher bereits nutzbar ist. Es bleibt eine Warnung mit dem exakten Repo-Root-Befehl fuer `npm run bootstrap`, falls Sie gepackte Artefakte bauen wollen.

Alternativ erstellen Sie `.env` manuell:

```env
# Claude ueber API-Schluessel
ANTHROPIC_API_KEY=sk-ant-...

# Oder Claude ueber Subscription-Token
# 1. claude auth login --claudeai
# 2. claude setup-token
ANTHROPIC_AUTH_MODE=claude-subscription
ANTHROPIC_AUTH_TOKEN=sk-ant-sid01-...

UNITY_PROJECT_PATH=/path/to/your/UnityProject  # Muss Assets/ enthalten
JWT_SECRET=<generieren mit: openssl rand -hex 64>
```

### 3. Starten

```bash
# Smarter Launcher: startet bei Bedarf zuerst das Setup, sonst das Auswahlpanel
strada

# Gespeicherten Standardkanal direkt im Daemon-Modus starten
strada --daemon

# Mit Standard-Web-Kanal starten
strada start

# Interaktiver CLI-Modus (schnellster Weg zum Testen)
strada start --channel cli

# Daemon-Modus (24/7 autonomer Betrieb mit proaktiven Ausloesern)
strada start --channel web --daemon

# Andere Chat-Kanaele
strada start --channel telegram
strada start --channel discord
strada start --channel slack
strada start --channel teams

# Staendiger Supervisor mit automatischem Neustart
strada supervise --channel web
```

```powershell
# Windows PowerShell Source-Launcher
.\strada.ps1
.\strada.ps1 --daemon
.\strada.ps1 start
.\strada.ps1 start --channel cli
.\strada.ps1 start --channel web --daemon
```

### 4. CLI-Befehle

```bash
./strada                  # Kanonischer Launcher fuer den Source-Checkout
.\strada.ps1             # Windows PowerShell Source-Launcher
strada.cmd               # Windows-Companion fuer die Eingabeaufforderung
./strada install-command  # Benutzerlokalen bare `strada`-Befehl installieren
./strada uninstall        # Installierten bare-Befehl und verwaltete PATH/Profile-Aenderungen entfernen
.\strada.ps1 uninstall   # Dasselbe aus dem Windows-Checkout
strada uninstall --purge-config # Auch Strada-Runtime-Dateien und erzeugte Checkout-Artefakte entfernen (fragt im Checkout vorher; --force ueberspringt die Frage; von git verfolgte Dateien bleiben immer)
strada                    # Smarter Launcher nach install-command
strada --daemon           # Gespeicherten Standardkanal im Daemon-Modus starten
strada --web              # Web-Kanal oeffnen oder auf einer frischen Maschine web-gefuertetes Setup fortsetzen
strada --terminal         # Terminal-Kanal oeffnen oder auf einer frischen Maschine Terminal-Setup erzwingen
.\strada.ps1 setup --web # Browser-Assistent direkt ueber PowerShell starten
.\strada.ps1 setup --terminal # Terminal-Assistent direkt ueber PowerShell starten
.\strada.ps1 doctor      # Bereitschafscheck ueber PowerShell
./strada setup --web      # Browser-Assistent direkt starten
./strada setup --terminal # Terminal-Assistent direkt verwenden
./strada doctor           # Installations-/Build-/Config-Bereitschaft pruefen
./strada start            # Agent starten
./strada supervise        # Mit Auto-Restart-Supervisor ausfuehren
./strada update           # Auf Updates pruefen und anwenden
./strada update --check   # Auf Updates pruefen ohne anzuwenden
./strada version-info     # Version, Installationsmethode und Update-Status anzeigen
```

### 5. Kommunizieren

Sobald der Agent laeuft, senden Sie eine Nachricht ueber Ihren konfigurierten Kanal:

```
> Analysiere die Projektstruktur
> Erstelle ein neues Modul namens "Combat" mit einem DamageSystem und einer HealthComponent
> Finde alle Systeme, die PositionComponent abfragen
> Fuehre den Build aus und behebe alle Fehler
```

**Web-Kanal:** Kein Terminal erforderlich -- interagieren Sie ueber das Web-Dashboard unter `localhost:3000`.

### 6. Automatische Updates

Strada.Brain prueft taeglich automatisch auf Updates und wendet diese an, wenn der Agent untaetig ist. Source-Checkouts und `./strada install-command`-Installationen aktualisieren sich ueber git — einschliesslich automatischer `npm install` fuer neue Abhaengigkeiten und einem Gesundheitscheck nach dem Update mit automatischem Rollback bei Fehlschlag. Nach einer erfolgreichen git-Aktualisierung schreibt Strada auch die installierten bare-command-Wrapper neu. npm-basierte Update-Befehle gelten erst, sobald eine oeffentliche npm-Veroeffentlichung existiert. Automatischer Neustart erfolgt nur unter `strada daemon`; bei direktem `strada start` erhaelt der Benutzer eine manuelle Neustart-Benachrichtigung. Sofortige Update-Pruefungen koennen ueber `POST /api/update` ausgeloest werden.

| Variable | Standard | Beschreibung |
|----------|----------|-------------|
| `AUTO_UPDATE_ENABLED` | `true` | Aktiviert/deaktiviert automatische Updates |
| `AUTO_UPDATE_INTERVAL_HOURS` | `24` | Prueffrequenz (Stunden) |
| `AUTO_UPDATE_IDLE_TIMEOUT_MIN` | `5` | Minuten Untaetigkeit vor Update-Anwendung |
| `AUTO_UPDATE_BUILD_TIMEOUT_MIN` | `15` | Minuten, die jeder Installations- oder Build-Schritt eines Updates (und seines Rollbacks) dauern darf, bevor das Update zurueckgerollt wird |
| `AUTO_UPDATE_CHANNEL` | `latest` | npm dist-tag: `stable` oder `latest` |
| `AUTO_UPDATE_NOTIFY` | `true` | Benachrichtigungen bei Update-Pruefungen und -Installationen senden |
| `AUTO_UPDATE_AUTO_RESTART` | `true` | Automatischer Neustart nach Update (`strada daemon` erforderlich) |

**Wenn ein Update fehlschlaegt oder wartet.** Scheitert Installation, Build oder Gesundheitscheck, wird der Checkout auf den vorherigen Commit zurueckgesetzt — ausser es wurden waehrend des Updates versionierte Dateien geaendert: Dann wird der Rollback verweigert, damit keine Arbeit verloren geht, und der Checkout behaelt den fehlgeschlagenen Commit. In beiden Faellen wird der fehlgeschlagene Commit (bzw. die npm-Version) in `.strada/auto-update-hold.json` zurueckgehalten (bei einer npm-Installation in einem eigenen Verzeichnis pro Installation unter dem Config-Root): Der Updater versucht ihn nie von selbst erneut und wartet vor jedem neueren Update eine Frist ab, die sich mit jedem weiteren Fehlschlag verdoppelt (ein Pruefintervall, dann das Doppelte, Vierfache, hoechstens Achtfache). `strada status` zeigt die Sperre, `POST /api/update` antwortet mit `held_back`, `strada update` versucht es sofort erneut, und ein erfolgreiches Update hebt sie auf. Nach einem Update startet der Daemon erst neu, wenn der Chat untaetig ist und keine Aufgabe laeuft; waehrend er wartet, protokolliert er das alle 30 Minuten, bittet nach zwei Stunden um einen manuellen Neustart und beginnt bis zum Neustart kein weiteres Update.

---

## Web-Portal

Das integrierte Web-Portal (`http://localhost:3000`) bietet einen vollstaendigen AI-Arbeitsbereich mit 4 kontextadaptiven Modi:

| Modus | Tastenkuerzel | Beschreibung |
|-------|---------------|-------------|
| **Chat** | `Alt+1` | Konversationsschnittstelle mit Dateianhang, Spracheingabe und Markdown-Rendering |
| **Monitor** | `Alt+2` | Echtzeit-DAG-Visualisierung von Zielzerlegung, Aufgabenstatus, Review-Pipeline und Interventionssteuerung |
| **Canvas** | `Alt+3` | Visueller Arbeitsbereich mit tldraw — 9 benutzerdefinierte Formen (CodeBlock, UMLClass, APIEndpoint, DataFlow usw.) automatisch aus Agenten-Ausgabe generiert |
| **Code** | `Alt+4` | IDE-aehnliche Ansicht mit Monaco-Editor (Multi-Tab, Syntax-Hervorhebung), Dateibaum-Explorer und Terminalausgabe |

**Automatische Umschaltung:** Das Portal wechselt automatisch den Modus basierend auf Agentenaktivitaet — Zielausfuehrung oeffnet Monitor, Dateischreiben oeffnet Code, visuelle Ausgabe oeffnet Canvas. Benutzer koennen mit manueller Modusauswahl uebersteuern; das Senden einer Chat-Nachricht setzt die Uebersteuerung zurueck.

**Tastenkuerzel:** `Alt+1-4` Moduswechsel, `Cmd/Ctrl+B` Seitenleiste umschalten, `Cmd/Ctrl+\` Sekundaerpanel umschalten, `Cmd/Ctrl+?` Tastenkuerzelhilfe.

**Technologie-Stack:** React 19, Vite, Tailwind CSS v4, shadcn/ui, Zustand, TanStack Query, Radix UI, ReactFlow, tldraw, Monaco Editor.

### Modernes UI mit Shadcn/UI + 21st.dev

Das Web-Portal bietet ein erstklassiges Glasmorphismus-Design, das von shadcn/ui und Community-Komponenten von [21st.dev](https://21st.dev) und [Magic UI](https://magicui.design) angetrieben wird:

- **Glasmorphismus-Thema**: `backdrop-blur`, transluzente Oberflaechen, Glow-Effekte und Micro-Interaktionen in allen Panels
- **Magic UI Komponenten**: NumberTicker (animierte Metriken), BlurFade (Seitenubergaenge), BorderBeam (aktive Karten), TypingAnimation ("Denkt nach..."-Indikator), SparklesText (Marken-Sparkles), ShimmerButton (Sende-Shimmer), CoolMode (Konfetti-Easter-Egg)
- **Sonner-Benachrichtigungen**: Toast-System mit automatischem Ausblenden, Schweregrad-Farben, Rueckgaenge-Aktionen + persistentes Benachrichtigungscenter-Sheet
- **Einklappbare Admin-Navigation**: 11 Admin-Seiten ueber die Seitenleiste mit routengesteuerter automatischer Erweiterung zugaenglich
- **Gemeinsame Primitive**: PageSkeleton, PageError, CopyButton, Sparkline, StatusDot, Badge, Sheet, ScrollArea, Input, Table

---

## Skill-Oekosystem

Skills sind optionale Funktionspakete, die Sie auf Strada.Brain installieren, teilen und darauf aufbauen koennen. Jeder Skill ist ein Verzeichnis mit einem `SKILL.md`-Manifest und optionaler Umgebungskonfiguration.

### Skills installieren

```bash
# Aus einem beliebigen oeffentlichen Git-Repository installieren
strada skill install https://github.com/okandemirel/strada-skill-example

# Alle installierten Skills und ihren Status auflisten
strada skill list

# Alle verwalteten Skills aktualisieren
strada skill update

# Oeffentliche Registry durchsuchen
strada skill search <Abfrage>

# Details zu einem installierten Skill anzeigen
strada skill info <Name>

# Einen Skill aktivieren oder deaktivieren
strada skill enable <Name>
strada skill disable <Name>

# Einen Skill entfernen
strada skill remove <Name>
```

### Einen Skill erstellen

Ein Skill ist ein Verzeichnis, das mindestens eine `SKILL.md`-Datei mit YAML-Frontmatter enthaelt:

```markdown
---
name: my-skill
version: 1.0.0
description: A short description of what this skill does
author: your-name
requires:
  bins:
    - some-cli-tool        # must exist in PATH
  env:
    - MY_API_KEY           # must be set
  skills:
    - another-skill        # dependency on another skill
capabilities:
  - code-generation
  - analysis
---

The body of SKILL.md is the system prompt or documentation injected into
the agent when this skill is active.
```

### 3-stufiges Laden

Skills werden aus drei Speicherorten in Prioritaetsreihenfolge erkannt:

| Stufe | Speicherort | Zweck |
|-------|-------------|-------|
| **workspace** | `.strada/skills/` im Projektverzeichnis | Projektspezifische Skills, hoechste Prioritaet |
| **managed** | `~/.strada/skills/` | Vom Benutzer installierte Skills via `strada skill install` |
| **bundled** | `src/skills/bundled/` im Strada.Brain-Checkout | Mit der Anwendung geliefert, immer verfuegbar |

Skills einer hoeherprioritaeren Stufe ueberschreiben gleichnamige Skills in niedrigeren Stufen. Ein Skill, dessen `requires`-Bedingungen nicht erfuellt sind, wird in den Status `gated` versetzt und von der aktiven Tool-Flaeche ausgeschlossen, bis seine Voraussetzungen erfuellt sind.

### Registry

Die oeffentliche Skill-Registry ist ein JSON-Index community-gepflegter Skills (11 Skills und wachsend). Fuehren Sie `strada skill search` aus, um sie zu durchsuchen. Jeder Eintrag listet das Git-Repository, die Beschreibung, Tags, Version und Autor. Die Registry-URL ist ueber `SKILL_REGISTRY_URL` konfigurierbar.

### Mitgelieferte Skills

| Skill | Beschreibung | Voraussetzungen |
|-------|-------------|-----------------|
| `hello-world` | Test-Skill, der Nachrichten zurueckgibt | Keine |
| `github-utils` | PR-Status, Issue-Liste, Repo-Info | `gh`-Binary |
| `unity-helpers` | Scripts finden, Szenen auflisten, Projektstruktur | Keine |
| `web-search` | URLs abrufen, DuckDuckGo-Suche | Keine |
| `file-utils` | Wortanzahl, Zeilenanzahl, Dateianalyse | Keine |
| `system-info` | Betriebszeit, CPU/Speicher/Festplatte, Netzwerk | Keine |
| `json-utils` | JSON formatieren, abfragen, vergleichen | Keine |

### Community-Skills

| Skill | Beschreibung | Voraussetzungen |
|-------|-------------|-----------------|
| `notion` | Seiten suchen, Inhalte lesen, Seiten erstellen | `NOTION_API_KEY` |
| `google-calendar` | Termine auflisten, erstellen, Tagesplan | `GOOGLE_CALENDAR_API_KEY` |
| `spotify` | Aktueller Titel, Suche, Wiedergabesteuerung | `SPOTIFY_CLIENT_ID`, `SPOTIFY_CLIENT_SECRET` |
| `home-assistant` | Geraetestatus, Ein-/Ausschalten, Service aufrufen | `HA_URL`, `HA_TOKEN` |

### Web-Portal-Marktplatz

Das Web-Portal bietet unter `/admin/skills` einen **Marktplatz**-Tab, ueber den Community-Skills gesucht und per Klick installiert werden koennen.

---

## Architektur

> **Agent Core v2 (in Arbeit, hinter standardmaessig deaktivierten Flags):** Der unten gezeigte reaktive `Orchestrator (PAOR Agent Loop)` wird derzeit auf eine vereinheitlichte Control Plane in `src/agent-core/control/` migriert -- eine einzige `RunClock` / `Budget` / `FailureLedger` / ein typisierter `CancelReason`, die die verstreuten 5 Timeouts + 3 Fehlerzaehler von v1 ersetzen -- erreichbar ueber eine `AgentRunner`-Naht (`src/agent-core/runner/`). Es handelt sich um eine Strangler-Fig-Neuschreibung, die das Incident-Hardening von v1 bewahrt; **jedes Flag ist standardmaessig deaktiviert, das aktuelle Verhalten ist also byte-identisch zu v1.** Siehe [`src/agent-core/README.md`](src/agent-core/README.md) und [`plans/agent-core-v2/`](plans/agent-core-v2/).

```
+-----------------------------------------------------------------+
|  Chat-Kanaele + Web-Portal (4-Modi, shadcn/ui + Magic UI)        |
|  Web | Telegram | Discord | Slack | CLI | Teams                 |
+------------------------------+----------------------------------+
                               |
                    IChannelAdapter-Interface
                               |
+------------------------------v----------------------------------+
|  Orchestrator (PAOR-Agentenschleife)                             |
|  Planen -> Handeln -> Beobachten -> Reflektieren Zustandsmaschine|
|  Instinktabruf, Fehlerklassifikation, automatische Neuplanung   |
+-------+--------------+-------------+-----------+----------------+
        |              |             |           |
+-------v------+ +-----v------+ +---v--------+ +v-----------------+
| KI-Anbieter  | | 40+ Tools  | | Kontext    | | Lernsystem       |
| Claude (prim)| | Datei-I/O  | | AgentDB    | | TypedEventBus    |
| OpenAI, Kimi | | Git-Ops    | | (SQLite +  | | Hybride gewich-  |
| DeepSeek,Qwen| | Shell-Ausf.| |  HNSW)     | |  tete Bewertung  |
| MiniMax, Groq| | .NET Build | | RAG-Vekt.  | | Instinkt-Lebens- |
| Ollama +mehr | | Strada-Gen | | Identitaet | |  zyklus          |
+--------------+ +------+-----+ +---+--------+ | Tool-Ketten      |
                        |           |           +--+---------------+
                +-------v-----------v--------------v------+
                |  Goal Decomposer + Supervisor           |
                |  Dispatcher: DAG decomposition, wave-   |
                |  based parallel execution, failure      |
                +---------+------------------+------------+
                          |                  |
          +---------------v------+  +--------v--------------------+
          | Multi-Agent Manager  |  | Task Delegation             |
          | Per-channel sessions |  | TierRouter (4-tier)         |
          | AgentBudgetTracker   |  | DelegationTool + Manager    |
          | AgentRegistry        |  | Max depth 2, budget-aware   |
          +---------------+------+  +--------+--------------------+
                          |                  |
                +---------v------------------v------------+
                |  Memory Decay & Consolidation           |
                |  Exponential decay, idle consolidation   |
                |  HNSW clustering, soft-delete + undo     |
                +-----------------------------------------+
                               |
            +------------------v-------------------+
            |  Daemon (HeartbeatLoop)              |
            |  Cron, file-watch, checklist,        |
            |  webhook, deploy triggers            |
            |  Circuit breakers, budget tracking,  |
            |  trigger deduplication                |
            |  Notification router + digest reports |
            +------------------+-------------------+
                               |
            +------------------v-------------------+
            |  Deployment Subsystem                |
            |  ReadinessChecker, DeployTrigger      |
            |  DeploymentExecutor                   |
            |  Approval gate + circuit breaker      |
            +--------------------------------------+
```

### Wie die Agent-Schleife funktioniert

1. **Nachricht eingeht** von einem Chat-Kanal (Text, Bilder, Video, Audio oder Dokumente)
2. **Gedaechtnisabruf** -- AgentDB-Hybridsuche (70% semantisch HNSW + 30% TF-IDF) findet die relevantesten vergangenen Gespraeche
3. **RAG-Abruf** -- semantische Suche ueber Ihre C#-Codebasis (HNSW-Vektoren, Top 6 Ergebnisse)
4. **Instinktabruf** -- fragt proaktiv aufgabenrelevante gelernte Muster ab (semantisch + Schluesselwort-Abgleich)
5. **Identitaetskontext** -- injiziert persistente Agentenidentitaet (UUID, Startzaehler, Betriebszeit, Absturz-Wiederherstellungsstatus)
6. **Runtime-Self-Improvement-Schicht** -- aktive Laufzeit-Artefakte (`skill`, `workflow`, `knowledge_patch`) injizieren interne Anleitung; Shadow-Artefakte bleiben nur zur Auswertung
7. **Ausfuehrungs-Replay-Schicht** -- vorherige Erfolgs-/Fehlerzweige der gleichen Welt werden vor Planungswiederholungen injiziert
8. **PLAN-Phase** -- LLM erstellt einen nummerierten Plan, informiert durch gelernte Erkenntnisse und vergangene Fehler
9. **HANDELN-Phase** -- LLM fuehrt Werkzeugaufrufe gemaess dem Plan aus
10. **BEOBACHTEN** -- Ergebnisse werden aufgezeichnet; Fehlerwiederherstellung analysiert Ausfaelle; Fehlerklassifikator kategorisiert Fehler
11. **REFLEKTIEREN** -- alle 3 Schritte (oder bei Fehler) entscheidet das LLM: **FORTFAHREN**, **NEU PLANEN** oder **FERTIG**
12. **Automatische Neuplanung** -- bei 3+ aufeinanderfolgenden gleichartigen Fehlern wird ein neuer Ansatz erzwungen, der fehlgeschlagene Strategien vermeidet
13. **Wiederholung** bis zu 50 Iterationen bis zur Fertigstellung
14. **Lernen** -- Tool-Ergebnisse fliessen ueber TypedEventBus in die Lern-Pipeline zur sofortigen Musterspeicherung
15. **Antwort gesendet** an den Benutzer ueber den Kanal (Streaming wenn unterstuetzt)

---

## Speichersystem

Das aktive Speicher-Backend ist `AgentDBMemory` -- SQLite mit HNSW-Vektorindizierung und einer dreistufigen Auto-Tiering-Architektur.

**Dreistufiger Speicher:**
- **Arbeitsspeicher** -- aktiver Sitzungskontext, automatische Befoerderung nach anhaltender Nutzung
- **Ephemerer Speicher** -- Kurzzeitablage, automatische Bereinigung bei Erreichen der Kapazitaetsgrenzen
- **Persistenter Speicher** -- Langzeitablage, Befoerderung aus dem ephemeren Speicher basierend auf Zugriffshaeufigkeit und Wichtigkeit

**Funktionsweise:**
- Der Sitzungsverlauf wird mit anbieterbewussten Schwellenwerten gekuerzt; gekuerzte Abschnitte werden vor dem Verlassen des aktiven Kontextfensters im Speicher persistiert
- Hybridabruf kombiniert 70% semantische Aehnlichkeit (HNSW-Vektoren) mit 30% TF-IDF-Schluesselwort-Abgleich
- Das Tool `strada_analyze_project` speichert die Projektstrukturanalyse im Cache fuer sofortige Kontexteinspeisung
- Der Speicher bleibt ueber Neustarts hinweg im Verzeichnis `MEMORY_DB_PATH` erhalten (Standard: `.strada-memory/`)
- Der Sitzungs-Summarizer aktualisiert den Aufgabenausfuehrungs-Speicher alle 10 aktiven Nachrichten und erneut beim Sitzungsabschluss
- Automatische Migration vom alten FileMemoryManager erfolgt beim ersten Start

**Fallback:** Falls die AgentDB-Initialisierung fehlschlaegt, wechselt das System automatisch zum `FileMemoryManager` (JSON + TF-IDF).

---

## Codebase Memory Vault

Der **Codebase Memory Vault** ist eine persistente, projektspezifische Gedaechtnisschicht, die das wiederholte Einlesen derselben Dateien pro Anfrage durch eine vorindexierte hybride (BM25 + Vektor) und symbolische (PPR ueber Call-/Import-Graph) Suche ersetzt. Der Vault versteht sowohl Unity-Projekte als auch Strada.Brains eigenen Quellcode (**SelfVault**) und liefert damit **massive Token-Einsparungen** bei gleichzeitig besserer Code-Navigation.

Ausfuehrliche Doku: [docs/vault.de.md](docs/vault.de.md) — vollstaendige deutsche Anleitung mit Architektur, HTTP-API, Portal-UI und Sicherheits-Hardening.

**Highlights:**

- **Hybrid-Suche (Phase 1)** — BM25 (FTS5) + HNSW-Vektoren fusioniert via Reciprocal Rank Fusion (k = 60), token-budgetiertes Chunk-Packing, xxhash64-Short-Circuit.
- **Symbolgraph (Phase 2)** — Tree-sitter WASM-Extraktoren fuer TypeScript, C# und Markdown-Wikilinks; Personalized PageRank re-ranked Ergebnisse entlang des Call-/Import-Graphs, wenn `focusFiles` gesetzt ist.
- **SelfVault** — Strada.Brain indexiert seinen eigenen Quellcode (`src/`, `web-portal/src/`, `tests/`, `docs/`), um sich selbst besser zu erweitern und zu debuggen.
- **Drei Update-Pfade** — chokidar-Watcher (800 ms Debounce) fuer FS-Aenderungen, Write-Hook (200 ms Budget) fuer Agent-Writes, manueller `/vault sync` fuer Full-Reindex.
- **Storage pro Projekt** — `<project>/.strada/vault/index.db` (SQLite, WAL + FK) plus `graph.canvas` (JSON Canvas 1.0).
- **Portal-UI** — `/admin/vaults` mit **Files**-, **Search**- und **Graph**-Tab (via `@xyflow/react` + `@dagrejs/dagre`, keine neuen Frontend-Abhaengigkeiten).
- **Security-Hardened** — atomare Canvas-Writes, Symlink-Skip, Request-Body-DoS-Cap, orphaned-Edge-GC, normalized PPR-Damping, 2 MB Extraktions-Cap, bounded `findCallers`.

**Schnellstart:**

```bash
export STRADA_VAULT_ENABLED=true
npm start

# Im Chat
/vault init /path/to/unity/project
/vault sync
/vault status
```

**Konfiguration** (`config.vault`, Default aus):

| Schluessel | Default | Zweck |
|------------|---------|-------|
| `enabled` | `false` | Master-Schalter (`STRADA_VAULT_ENABLED=true`) |
| `writeHookBudgetMs` | `200` | Max. synchroner Write-Hook in ms |
| `debounceMs` | `800` | chokidar-Debounce in ms |
| `self.enabled` | `true` | SelfVault aktivieren |

**Phase 3 (in Planung):** Haiku-basierte Rolling Summaries, FrameworkVault-Upgrade mit semantischer Suche + Docstring-Extraktion, bidirektionale Kopplung mit der Lernpipeline.

---

## Lernsystem

Das Lernsystem beobachtet das Agentenverhalten und lernt aus Fehlern durch eine ereignisgesteuerte Pipeline.

**Ereignisgesteuerte Pipeline:**
- Tool-Ergebnisse fliessen ueber `TypedEventBus` in eine serielle `LearningQueue` zur sofortigen Verarbeitung
- Keine Timer-basierte Stapelverarbeitung -- Muster werden erkannt und gespeichert, sobald sie auftreten
- Die `LearningQueue` verwendet begrenztes FIFO mit Fehlerisolation (Lernfehler bringen den Agenten nie zum Absturz)

**Hybride gewichtete Konfidenzbewertung:**
- Konfidenz = gewichtete Summe von 5 Faktoren: Erfolgsrate (0.35), Musterstaerke (0.25), Aktualitaet (0.20), Kontextübereinstimmung (0.15), Verifikation (0.05)
- Bewertungswerte (0.0-1.0) aktualisieren Alpha/Beta-Evidenzzaehler fuer Konfidenzintervalle
- Alpha/Beta-Parameter werden fuer Unsicherheitsschaetzung beibehalten, aber nicht fuer die primaere Konfidenzberechnung verwendet

**Instinkt-Lebenszyklus:**
- **Vorgeschlagen** (neu) -- unter 0.7 Konfidenz
- **Aktiv** -- zwischen 0.7 und 0.9 Konfidenz
- **Entwickelt** -- ueber 0.9, zur Befoerderung auf permanent vorgeschlagen
- **Veraltet** -- unter 0.3, zur Entfernung markiert
- **Abkuehlphase** -- 7-Tage-Fenster mit Mindestbeobachtungsanforderungen vor Statusaenderungen
- **Permanent** -- eingefroren, keine weiteren Konfidenz-Aktualisierungen

**Aktiver Abruf:** Instinkte werden zu Beginn jeder Aufgabe ueber den `InstinctRetriever` proaktiv abgefragt. Er sucht mit Schluesselwort-Aehnlichkeit und HNSW-Vektor-Einbettungen nach relevanten gelernten Mustern, die in den PLAN-Phasen-Prompt injiziert werden.

**Sitzungsuebergreifendes Lernen:** Instinkte tragen Herkunftsmetadaten (Quellsitzung, Sitzungsanzahl) fuer den sitzungsuebergreifenden Wissenstransfer.

---

## Zielzerlegung

Komplexe mehrstufige Anfragen werden automatisch in einen gerichteten azyklischen Graphen (DAG) von Teilzielen zerlegt.

**GoalDecomposer:**
- Heuristische Vorpruefung vermeidet LLM-Aufrufe fuer einfache Aufgaben (Musterabgleich auf Komplexitaetsindikatoren)
- LLM generiert DAG-Strukturen mit Abhaengigkeitskanten und optionaler rekursiver Tiefe (bis zu 3 Ebenen)
- Kahn-Algorithmus validiert zyklenfreie DAG-Struktur
- Reaktive Neuzerlegung: Wenn ein Knoten fehlschlaegt, kann er in kleinere Wiederherstellungsschritte aufgeteilt werden

**Zielausfuehrung (ueber SupervisorDispatcher):**
- Wellenbasierte parallele Ausfuehrung respektiert die Abhaengigkeitsreihenfolge
- Semaphor-basierte Nebenlaeufigkeitsbegrenzung (`SUPERVISOR_MAX_PARALLEL_NODES`)
- Fehlerbudgets (`SUPERVISOR_MAX_FAILURE_BUDGET`) mit konfigurierbaren Schwellenwerten
- Knotenweises Timeout mit AbortSignal-Weitergabe an die Fetch-Schicht
- Gesundheitsbewusster Anbieter-Fallback ueber ProviderHealthRegistry
- Persistenter Zielbaum-Status ueber `GoalStorage` (SQLite) fuer Wiederaufnahme nach Neustart

---

## Tool-Ketten-Synthese

Der Agent erkennt und synthetisiert automatisch mehrstufige Tool-Kettenmuster zu wiederverwendbaren zusammengesetzten Tools.

**Pipeline:**
1. **ChainDetector** -- analysiert Trajektoriendaten, um wiederkehrende Tool-Sequenzen zu finden (z.B. `file_read` -> `file_edit` -> `dotnet_build`)
2. **ChainSynthesizer** -- nutzt LLM zur Generierung eines `CompositeTool` mit korrektem Ein-/Ausgabe-Mapping und Beschreibung
3. **ChainValidator** -- Validierung nach der Synthese mit Laufzeit-Feedback; verfolgt den Ausfuehrungserfolg von Ketten ueber gewichtete Konfidenzbewertung
4. **ChainManager** -- Lebenszyklus-Orchestrator: laedt bestehende Ketten beim Start, fuehrt periodische Erkennung durch, invalidiert Ketten automatisch wenn Komponenten-Tools entfernt werden

**Sicherheit:** Zusammengesetzte Tools erben die restriktivsten Sicherheitsflags ihrer Komponenten-Tools.

**V2-Erweiterungen:**
- **DAG-Ausfuehrung** -- Ketten mit unabhaengigen Schritten laufen parallel
- **Saga-Rollback** -- bei Fehlern werden vorherige Schritte rueckgaengig gemacht
- **Ketten-Versionierung** -- alte Versionen werden archiviert

**Konfidenz-Kaskade:** Ketten-Instinkte folgen demselben Konfidenz-Lebenszyklus wie regulaere Instinkte. Ketten, die unter die Veraltungsschwelle fallen, werden automatisch deregistriert.

---

## Multi-Agent-Orchestrierung

Das Multi-Agent-System ermoeglicht die gleichzeitige Verwaltung mehrerer Agenten mit kanalbasierter Sitzungsisolation.

**Komponenten:**
- **AgentManager** -- verwaltet Agenten-Lebenszyklus mit kanalbasierter Sitzungsisolation
- **AgentBudgetTracker** -- agentbasiertes Budget-Tracking mit konfigurierbaren Limits
- **AgentRegistry** -- zentrale Registrierung aller aktiven Agenten

**Aktivierung:** Standardmaessig aktiviert. Setzen Sie `MULTI_AGENT_ENABLED=false`, um das Legacy-Single-Agent-Verhalten zu verwenden.
Frische Setups schreiben ausserdem `TASK_DELEGATION_ENABLED=true`; Delegation initialisiert dennoch nur, wenn Multi-Agent aktiv bleibt.

---

## Aufgabendelegation

Das Delegationssystem ermoeglicht es Agenten, Aufgaben an andere Agenten zu delegieren.

**Komponenten:**
- **TierRouter** -- 4-stufiges Routing zur Auswahl des optimalen Agenten fuer eine Aufgabe
- **DelegationManager** -- Lebenszyklus-Verwaltung delegierter Aufgaben mit maximaler Tiefe von 2
- **DelegationTool** -- Tool-Schnittstelle fuer die Agenten-zu-Agenten-Delegation
- Budgetbewusst -- delegierte Aufgaben werden gegen das Budget des delegierenden Agenten verrechnet

**Aktivierung:** Frische Setups schreiben `TASK_DELEGATION_ENABLED=true` standardmaessig. Delegation initialisiert trotzdem nur, wenn auch `MULTI_AGENT_ENABLED=true` ist.

---

## Gedaechtnisverfall und Konsolidierung

Das Gedaechtnissystem unterstuetzt nun automatischen Verfall und Konsolidierung von Eintraegen.

**Verfall:**
- Exponentieller Verfall basierend auf dem Alter und der Zugriffsfrequenz von Eintraegen
- Instinkte sind vom Verfall ausgenommen -- sie verfallen nie

**Konsolidierung:**
- Leerlauf-Konsolidierung mit HNSW-Clustering fasst aehnliche Eintraege zusammen
- Soft-Delete mit Rueckgaengig-Funktion -- konsolidierte Eintraege koennen wiederhergestellt werden

---

## Deployment-Subsystem

Das Deployment-Subsystem ermoeglicht automatisierte Deployments mit Sicherheitsgates.

**Komponenten:**
- **ReadinessChecker** -- prueft Deployment-Voraussetzungen (Tests, Build, Konfiguration)
- **DeployTrigger** -- Genehmigungswarteschlange fuer Deployment-Anfragen mit konfigurierbarer Ablaufzeit
- **DeploymentExecutor** -- fuehrt Deployments aus mit integriertem Rollback bei Fehlern
- **Circuit Breaker** -- unterbricht Deployments bei wiederholten Fehlern

**Aktivierung:** Standardmaessig deaktiviert. Opt-in ueber `DEPLOY_ENABLED=true`.

---

### Agent Core (Autonomer OODA-Loop)

Wenn der Daemon-Modus aktiv ist, fuehrt der Agent Core eine kontinuierliche Beobachten-Orientieren-Entscheiden-Handeln-Schleife aus:

- **Beobachten**: Sammelt den Umgebungsstatus aus dem registrierten Beobachter-Set. Die Standard-Daemon-Verdrahtung nutzt derzeit Trigger-, User-Activity- und Git-State-Beobachter; Build/Test-Beobachter werden nur zugeschaltet, wenn diese Runtime-Signale verfuegbar sind
- **Orientieren**: Bewertet Beobachtungen mittels lernbasierter Priorisierung (PriorityScorer mit Instinkt-Integration)
- **Entscheiden**: LLM-Reasoning mit budgetbewusster Drosselung (30s Mindestintervall, Prioritaetsschwelle, Budget-Untergrenze)
- **Handeln**: Reicht Ziele ein, benachrichtigt den Benutzer oder wartet (der Agent kann entscheiden "nichts zu tun")

Sicherheit: tickInFlight-Schutz, Ratenbegrenzung, Budget-Untergrenze (10%) und DaemonSecurityPolicy-Durchsetzung.
Autoritaetsgrenze: Agent Core ist ein proaktiver Zielgenerator und Benachrichtigungs-Layer, kein paralleler Ersatz fuer den PAOR-Executor. Interaktive und Hintergrund-Aufgaben laufen weiterhin durch die PAOR-Schleife des Orchestrators, die Verifier-Pipeline und die gemeinsame Loop-Recovery-Steuerung.

### Multi-Provider Intelligentes Routing

Bei 2+ konfigurierten Anbietern routet Strada.Brain Aufgaben automatisch zum optimalen Anbieter:

| Aufgabentyp | Routing-Strategie |
|-------------|------------------|
| Planung | Groesstes Kontextfenster (Claude > GPT > Gemini) |
| Code-Generierung | Starke Tool-Aufrufe (Claude > Kimi > OpenAI) |
| Code-Review | Anderes Modell als der Executor (Diversitaets-Bias) |
| Einfache Fragen | Schnellstes/Guenstigstes (Groq > Kimi > Ollama) |
| Debugging | Starke Fehleranalyse |

**Presets**: `budget` (kostenoptimiert), `balanced` (Standard), `performance` (Qualitaet zuerst)
**PAOR-Phasen-Wechsel**: Verschiedene Anbieter fuer Planungs- vs. Ausfuehrungs- vs. Reflexionsphasen.
**Konsens**: Niedrige Konfidenz → automatische Zweitmeinung von einem anderen Anbieter.

### Strada.MCP-Integration

Strada.Brain erkennt [Strada.MCP](https://github.com/okandemirel/Strada.MCP) (Unity MCP-Server) und informiert den Agenten ueber verfuegbare MCP-Faehigkeiten einschliesslich Laufzeitsteuerung, Dateioperationen, Git, .NET-Build, Code-Analyse und Szenen-/Prefab-Verwaltung. Nur aktuell nutzbare MCP-Action-Tools gelangen in die Worker-Toolflaeche; Bridge-/Runtime-beschraenkte MCP-Faehigkeiten bleiben weiterhin authoritative docs/resources.

---

## Daemon-Modus

Der Daemon bietet 24/7-Autonombetrieb mit einem Heartbeat-gesteuerten Ausloesersystem. Wenn der Daemon-Modus aktiv ist, laeuft der **Agent Core OODA-Loop** innerhalb der Daemon-Ticks, beobachtet die Umgebung und handelt proaktiv zwischen Benutzerinteraktionen. Der Befehl `/autonomous on` propagiert jetzt an die DaemonSecurityPolicy und ermoeglicht vollatonomen Betrieb ohne Genehmigungsaufforderungen pro Aktion.

```bash
npm run dev -- daemon --channel web
```

**HeartbeatLoop:**
- Konfigurierbares Tick-Intervall wertet registrierte Ausloeser in jedem Zyklus aus
- Sequentielle Ausloeserauswertung verhindert Budget-Wettlaufbedingungen
- Persistiert den Laufzustand fuer Absturz-Wiederherstellung

**Ausloesertypen:**
- **Cron** -- geplante Aufgaben mit Cron-Ausdruecken
- **File Watch** -- ueberwacht Dateisystemaenderungen in konfigurierten Pfaden
- **Checkliste** -- loest aus, wenn Checklisten-Eintraege faellig werden
- **Webhook** -- HTTP-POST-Endpunkt loest Aufgaben bei eingehenden Anfragen aus
- **Deploy** -- wird ausgeloest wenn Deployment-Bedingungen erfuellt sind (Genehmigungsgate erforderlich)

**Widerstandsfaehigkeit:**
- **Circuit Breakers** -- pro Ausloeser mit exponentiellem Backoff-Cooldown, ueber Neustarts hinweg persistiert
- **Budget-Tracking** -- taegliche USD-Ausgabenobergrenze mit Warnschwellen-Ereignissen
- **Ausloeser-Deduplizierung** -- inhaltsbasierte und Cooldown-basierte Unterdrueckung verhindert doppelte Ausloesung
- **Ueberlappungsunterdrueckung** -- ueberspringt Ausloeser, die bereits eine aktive Aufgabe ausfuehren

**Sicherheit:**
- `DaemonSecurityPolicy` steuert, welche Tools bei Daemon-ausgeloesten Operationen eine Benutzergenehmigung erfordern
- `ApprovalQueue` mit konfigurierbarer Ablaufzeit fuer Schreiboperationen

**Berichtswesen:**
- `NotificationRouter` leitet Ereignisse basierend auf Dringlichkeitsstufe (still/niedrig/mittel/hoch/kritisch) an konfigurierte Kanaele weiter
- Ratenbegrenzung pro Dringlichkeit und Ruhezeitenunterstuetzung (nicht-kritische Benachrichtigungen werden gepuffert)
- `DigestReporter` generiert periodische Zusammenfassungsberichte
- Alle Benachrichtigungen werden im SQLite-Verlauf protokolliert

---

## Identitaetssystem

Der Agent pflegt eine persistente Identitaet ueber Sitzungen und Neustarts hinweg.

**IdentityStateManager** (SQLite-gestuetzt):
- Einzigartige Agenten-UUID, generiert beim ersten Start
- Startzaehler, kumulative Betriebszeit, Zeitstempel der letzten Aktivitaet
- Gesamtzaehler fuer Nachrichten und Aufgaben
- Erkennung sauberer Herunterfahrvorgaenge fuer Absturz-Wiederherstellung
- In-Memory-Zaehler-Cache mit periodischer Speicherung zur Minimierung von SQLite-Schreibvorgaengen

**Benutzerpraeferenzen und Web-Kontinuitaet:**
- Natuerlichsprachliche Praeferenzen wie Assistentenname, Antwortformat und Ultrathink-Modus werden im Benutzerprofil-Speicher persistiert
- Der Web-Kanal haelt ein stabiles Browser-Profil via `profileId` + `profileToken`; Wiederverbindungen verwenden ein rotierendes `reconnectToken`
- Ein Refresh von `localhost` behaelt denselben logischen Web-Benutzer, solange der Browser-Speicher intakt ist und der Benutzer die Sitzung nicht explizit zurueckgesetzt hat

**Absturz-Wiederherstellung:**
- Beim Start wird, falls die vorherige Sitzung nicht sauber beendet wurde, ein `CrashRecoveryContext` erstellt
- Enthaelt Ausfallzeitdauer, unterbrochene Zielbaeume und Startzaehler
- Wird in den System-Prompt injiziert, damit das LLM den Absturz natuerlich bestaetigen und unterbrochene Arbeit fortsetzen kann

---

## Konfigurationsreferenz

Alle Konfigurationen erfolgen ueber Umgebungsvariablen. Siehe `.env.example` fuer die vollstaendige Liste.

### Minimale Laufzeitkonfiguration

| Variable | Beschreibung |
|----------|-------------|
| `UNITY_PROJECT_PATH` | Absoluter Pfad zum Stammverzeichnis Ihres Unity-Projekts (muss `Assets/` enthalten) |

### KI-Anbieter

Jeder unterstuetzte gehostete Anbieter funktioniert. Alle unten aufgefuehrten Anbieter sind bereits implementiert; die meisten benoetigen einen API-Schluessel zur Aktivierung, und fuer Konversationen werden auch Claude-Subscription-Tokens sowie lokale ChatGPT/Codex-Subscriptions unterstuetzt.

| Variable | Anbieter | Standard-Modell |
|----------|----------|-----------------|
| `ANTHROPIC_API_KEY` | Claude API-Schluessel | `claude-sonnet-4-20250514` |
| `ANTHROPIC_AUTH_MODE` | Claude-Authentifizierungsmodus | `api-key` (Standard) oder `claude-subscription` |
| `ANTHROPIC_AUTH_TOKEN` | Claude-Subscription-Bearer-Token | erzeugt via `claude setup-token`, wenn `ANTHROPIC_AUTH_MODE=claude-subscription` |
| `OPENAI_API_KEY` | OpenAI | `gpt-4o` |
| `DEEPSEEK_API_KEY` | DeepSeek | `deepseek-chat` |
| `GROQ_API_KEY` | Groq | `llama-3.3-70b-versatile` |
| `QWEN_API_KEY` | Alibaba Qwen | `qwen-plus` |
| `KIMI_API_KEY` | Moonshot Kimi | `moonshot-v1-8k` |
| `MINIMAX_API_KEY` | MiniMax | `MiniMax-M2.7` |
| `MISTRAL_API_KEY` | Mistral AI | `mistral-large-latest` |
| `TOGETHER_API_KEY` | Together AI | `meta-llama/Llama-3-70b-chat-hf` |
| `FIREWORKS_API_KEY` | Fireworks AI | `accounts/fireworks/models/llama-v3p1-70b-instruct` |
| `GEMINI_API_KEY` | Google Gemini | `gemini-pro` |
| `OLLAMA_BASE_URL` | Ollama (lokal) | `llama3` |
| `PROVIDER_CHAIN` | Failover-Reihenfolge | z.B. `claude,kimi,deepseek,ollama` |
| `OPENAI_AUTH_MODE` | OpenAI-Authentifizierungsmodus | `api-key` (Standard) oder `chatgpt-subscription` |
| `OPENAI_CHATGPT_AUTH_FILE` | Optionale Codex-Auth-Datei | Standard: `~/.codex/auth.json` bei `OPENAI_AUTH_MODE=chatgpt-subscription` |

**Anbieter-Kette:** Setzen Sie `PROVIDER_CHAIN` auf eine kommagetrennte Liste von Anbieternamen. Strada bleibt die Control Plane und nutzt diese Kette als Standard-Orchestrierungspool fuer den primaeren Ausfuehrungs-Worker, das Supervisor-Routing und Fallbacks. Beispiel: `PROVIDER_CHAIN=kimi,deepseek,claude` verwendet Kimi zuerst, DeepSeek wenn Kimi fehlschlaegt, dann Claude.
`claude` kann entweder ueber `ANTHROPIC_API_KEY` oder ueber `ANTHROPIC_AUTH_MODE=claude-subscription` mit `ANTHROPIC_AUTH_TOKEN` betrieben werden; `openai` kann entweder `OPENAI_API_KEY` oder die lokale ChatGPT/Codex-Subscription-Session verwenden.
Auch Klaerungen laufen jetzt ueber diese Control Plane. Ein Worker darf eine Rueckfrage vorschlagen, aber Strada fuehrt zuerst intern eine `clarification-review`-Phase aus, bevor daraus ein `ask_user`-Turn werden darf.
Auch der Abschluss laeuft jetzt ueber eine interne Verifier-Pipeline. Build-Verifikation, Targeted-Repro/Failing-Path-Pruefung, Log-Review, Strada-Conformance und Completion-Review muessen sauber sein, bevor Strada fertig ist. `/routing info` und das Dashboard zeigen jetzt sowohl Laufzeitspuren als auch Phase-Outcomes (`approved`, `continued`, `replanned`, `blocked`).
Strada fuehrt jetzt zudem pro Aufgabe ein internes execution journal und rollback memory. Replans koennen den letzten stabilen Checkpoint, erschoepfte Branches, einen project/world anchor und adaptive phase scores nutzen, die ohne hardcoded Provider-Lore in das Routing zurueckfliessen. Diese Scores beruecksichtigen jetzt auch verifier clean rate, rollback pressure, retry count, repeated failure fingerprints, repeated world-context failures, phase-local token cost, provider catalog freshness und official alignment / capability drift aus dem geteilten Provider-Katalog.
Der Speicher ist jetzt auch nach Rolle getrennt: user profile state haelt Namen/Preferences/Autonomy, task execution memory haelt session summaries/open items/rollback state, und project/world memory wird jetzt explizit aus dem aktiven Projektpfad plus gecachter AgentDB analysis in den Prompt injiziert. Task execution memory ist nur der `latest snapshot` fuer die aktive Identity; die `persisted chronology` eines exakten Task-Runs liegt nicht dort. Diese project/world-Schicht speist jetzt auch recovery memory und adaptive routing, waehrend semantic retrieval weiterhin lebende relevante Memory getrennt hinzufuegt.
Auch cross-session `execution replay` nutzt jetzt denselben Pfad: Strada schreibt project/world-aware recovery summaries in learning trajectories und injiziert die relevantesten frueheren success/failure branches als `Execution Replay`-Kontextschicht, bevor aehnliche Arbeit erneut versucht wird.
Die Replay-Korrelation wird jetzt auch mit chat-scoped `taskRunId` persistiert, damit gleichzeitige Tasks im selben Chat ihre Phase-Telemetrie und Recovery-History nicht vermischen. Die `persisted chronology` eines exakten Task-Runs liegt damit in learning trajectories / replay contexts mit demselben `taskRunId`.
Derselbe Learning-Pfad materialisiert jetzt auch Runtime-Self-Improvement-Artefakte: wiederkehrende High-Confidence-Muster werden zuerst als `skill`, `workflow` oder `knowledge_patch` im Zustand `shadow` angelegt; nur verifier-gestuetzte saubere Shadow-Runs duerfen sie zu `active` Guidance befoerdern. `/routing info` und Dashboard zeigen identity-scoped Telemetrie fuer das aktuelle Projekt: State, Samples und clean/retry/failure-Aufteilung.
Dieser replay context persistiert jetzt auch phase/provider telemetry, damit adaptive routing bei aehnlichen Aufgaben erfolgreiche Worker aus frueheren Trajectories wiederverwenden kann statt nur auf in-memory runtime history zu schauen.

**Wichtig:** `OPENAI_AUTH_MODE=chatgpt-subscription` gilt nur fuer OpenAI-Konversationszuege in Strada. Dadurch erhalten Sie kein OpenAI-API- oder Embedding-Kontingent. Wenn Sie `EMBEDDING_PROVIDER=openai` waehlen, brauchen Sie weiterhin `OPENAI_API_KEY`.
`ANTHROPIC_AUTH_MODE=claude-subscription` verwendet ein Bearer-Token aus einem lokalen Claude-Login (`claude auth login --claudeai`, dann `claude setup-token`). Anthropic dokumentiert claude.ai-Subscription-Auth als auf Claude Code und Claude.ai beschraenkt; dieser Modus ist daher eine fortgeschrittene Option auf eigenes Risiko.
Strada gibt offensichtliche naechste Schritte nicht an den Benutzer zurueck. Wenn ein Provider eine unvollstaendige Analyse liefert, den Benutzer fragt, was als Naechstes zu tun ist, oder ohne genug Belege eine breite Abschlussbehauptung aufstellt, oeffnet Strada die Schleife erneut, fuehrt einen weiteren Inspektions-/Review-Durchlauf aus und antwortet erst wieder, wenn das Ergebnis verifiziert ist oder ein echter externer Blocker bleibt.

### Chat-Kanaele

**Web:**
| Variable | Beschreibung |
|----------|-------------|
| `WEB_CHANNEL_PORT` | Port fuer Web-Dashboard (Standard: `3000`) |

**Telegram:**
| Variable | Beschreibung |
|----------|-------------|
| `TELEGRAM_BOT_TOKEN` | Token von @BotFather |
| `ALLOWED_TELEGRAM_USER_IDS` | Kommagetrennte Telegram-Benutzer-IDs (erforderlich, blockiert alle wenn leer) |

**Discord:**
| Variable | Beschreibung |
|----------|-------------|
| `DISCORD_BOT_TOKEN` | Discord-Bot-Token |
| `DISCORD_GUILD_ID` | Discord-Guild-ID |
| `ALLOWED_DISCORD_USER_IDS` | Kommagetrennte Benutzer-IDs (blockiert alle wenn leer) |
| `ALLOWED_DISCORD_ROLE_IDS` | Kommagetrennte Rollen-IDs fuer rollenbasierten Zugriff |

**Slack:**
| Variable | Beschreibung |
|----------|-------------|
| `SLACK_BOT_TOKEN` | `xoxb-...` Bot-Token |
| `SLACK_APP_TOKEN` | `xapp-...` App-Level-Token (fuer Socket-Modus) |
| `SLACK_SIGNING_SECRET` | Signaturgeheimnis der Slack-App |
| `ALLOWED_SLACK_USER_IDS` | Kommagetrennte Benutzer-IDs (**offen fuer alle wenn leer**) |
| `ALLOWED_SLACK_WORKSPACES` | Kommagetrennte Workspace-IDs (**offen fuer alle wenn leer**) |

**Teams:**
| Variable | Beschreibung |
|----------|-------------|
| `TEAMS_APP_ID` | Microsoft Teams App-ID |
| `TEAMS_APP_PASSWORD` | Microsoft Teams App-Passwort |
| `TEAMS_ALLOWED_USER_IDS` | Kommagetrennte Teams-Benutzer-IDs, die dem Bot schreiben duerfen |
| `TEAMS_ALLOW_OPEN_ACCESS` | Auf `true` setzen, um Teams-Eingangsverkehr ohne Benutzer-Erlaubnisliste zuzulassen |

### Funktionen

| Variable | Standard | Beschreibung |
|----------|----------|-------------|
| `RAG_ENABLED` | `true` | Semantische Code-Suche ueber Ihr C#-Projekt aktivieren |
| `EMBEDDING_PROVIDER` | `auto` | Embedding-Anbieter: `auto`, `openai`, `gemini`, `mistral`, `together`, `fireworks`, `qwen`, `ollama` |
| `EMBEDDING_DIMENSIONS` | (Anbieter-Standard) | Ausgabe-Vektordimensionen (Matryoshka: 128-3072 fuer Gemini/OpenAI) |
| `MEMORY_ENABLED` | `true` | Persistenten Konversationsspeicher aktivieren |
| `MEMORY_DB_PATH` | `.strada-memory` | Verzeichnis fuer Speicher-Datenbankdateien |
| `WEB_CHANNEL_PORT` | `3000` | Port fuer Web-Dashboard |
| `DASHBOARD_ENABLED` | `false` | HTTP-Monitoring-Dashboard aktivieren |
| `DASHBOARD_PORT` | `3100` | Dashboard-Server-Port |
| `ENABLE_WEBSOCKET_DASHBOARD` | `false` | WebSocket-Echtzeit-Dashboard aktivieren |
| `WEBSOCKET_DASHBOARD_PORT` | `3100` | WebSocket-Dashboard-Server-Port |
| `WEBSOCKET_DASHBOARD_AUTH_TOKEN` | (nicht gesetzt) | Optionaler Bearer-Token fuer WebSocket-Dashboard-Auth; wenn gesetzt, schuetzt er auch Dashboard-APIs; wenn nicht gesetzt, bootstrappt das eingebettete Same-Origin-Dashboard automatisch ein prozessgebundenes Token |
| `WEBSOCKET_DASHBOARD_ALLOWED_ORIGINS` | (nicht gesetzt) | Kommagetrennte zusaetzliche erlaubte Urspruenge fuer das WebSocket-Dashboard |
| `LLM_STREAM_INITIAL_TIMEOUT_MS` | `600000` | Maximale Wartezeit (ms), bis eine Streaming-Antwort beginnt, bevor sie als blockiert gilt |
| `LLM_STREAM_STALL_TIMEOUT_MS` | `120000` | Maximale Luecke (ms) zwischen Streaming-Chunks, bevor eine laufende Antwort als blockiert gilt |
| `ENABLE_PROMETHEUS` | `false` | Prometheus-Metriken-Endpunkt aktivieren (Port 9090) |
| `MULTI_AGENT_ENABLED` | `true` | Multi-Agent-Orchestrierung aktivieren; auf `false` setzen fuer Legacy-Single-Agent-Modus |
| `TASK_MAX_CONCURRENT` | `3` | Maximale Anzahl gleichzeitig laufender Hintergrundaufgaben ueber verschiedene Gespraeche |
| `TASK_MESSAGE_BURST_WINDOW_MS` | `350` | Zeitfenster (ms) zum Zusammenfuehren schnell aufeinanderfolgender Benutzernachrichten zu einer Aufgabe |
| `TASK_MESSAGE_BURST_MAX_MESSAGES` | `8` | Maximale aufeinanderfolgende Nachrichten, die zu einem Aufgaben-Burst zusammengefuehrt werden |
| `TASK_DELEGATION_ENABLED` | `true` | Aufgabendelegation zwischen Agenten aktivieren; Delegation initialisiert nur bei `MULTI_AGENT_ENABLED=true` |
| `AGENT_MAX_DELEGATION_DEPTH` | `2` | Maximale Delegationskettentiefe |
| `AGENT_MAX_CONCURRENT_DELEGATIONS` | `3` | Maximale gleichzeitige Delegationen pro uebergeordnetem Agenten |
| `DELEGATION_VERBOSITY` | `normal` | Delegations-Logging-Ausfuehrlichkeit: `quiet`, `normal` oder `verbose` |
| `DEPLOY_ENABLED` | `false` | Deployment-Subsystem aktivieren |
| `SOUL_FILE` | `soul.md` | Pfad zur Agenten-Persoenlichkeitsdatei (Hot-Reload bei Aenderung) |
| `SOUL_FILE_WEB` | (nicht gesetzt) | Kanalspezifische Persoenlichkeit fuer den Web-Kanal |
| `SOUL_FILE_TELEGRAM` | (nicht gesetzt) | Kanalspezifische Persoenlichkeit fuer Telegram |
| `SOUL_FILE_DISCORD` | (nicht gesetzt) | Kanalspezifische Persoenlichkeit fuer Discord |
| `SOUL_FILE_SLACK` | (nicht gesetzt) | Kanalspezifische Persoenlichkeit fuer Slack |
| `READ_ONLY_MODE` | `false` | Alle Schreiboperationen blockieren |
| `LOG_LEVEL` | `info` | `error`, `warn`, `info` oder `debug` |

### Routing & Konsens

| Variable | Standard | Beschreibung |
|----------|----------|-------------|
| `ROUTING_PRESET` | `balanced` | Routing-Preset: `budget`, `balanced` oder `performance` |
| `ROUTING_PHASE_SWITCHING` | `true` | PAOR-Phasen-Wechsel ueber Anbieter aktivieren |
| `CONSENSUS_MODE` | `auto` | Konsens-Modus: `auto`, `critical-only`, `always` oder `disabled` |
| `CONSENSUS_THRESHOLD` | `0.5` | Konfidenzschwelle fuer Konsens-Ausloesung |
| `CONSENSUS_MAX_PROVIDERS` | `3` | Maximale Anbieter fuer Konsensabfrage |
| `MODEL_INTELLIGENCE_ENABLED` | `true` | Gemeinsame Live-Modell-/Anbieter-Katalogaktualisierung aktivieren |
| `MODEL_INTELLIGENCE_REFRESH_HOURS` | `24` | Aktualisierungsintervall fuer Modell-Metadaten und offizielle Anbieterquellen-Snapshots |
| `MODEL_INTELLIGENCE_PROVIDER_SOURCES_PATH` | `src/agents/providers/provider-sources.json` | JSON-Registry offizieller Anbieter-Dokumentations-/Nachrichten-URLs, die dynamische Anbieterfaehigkeiten und die Modellauswahl speisen |
| `STRADA_DAEMON_DAILY_BUDGET` | `1.0` | Taegliches Budget (USD) fuer Daemon-Modus |

### Ratenbegrenzung

| Variable | Standard | Beschreibung |
|----------|----------|-------------|
| `RATE_LIMIT_ENABLED` | `false` | Ratenbegrenzung aktivieren |
| `RATE_LIMIT_MESSAGES_PER_MINUTE` | `0` | Nachrichtenlimit pro Benutzer pro Minute (0 = unbegrenzt) |
| `RATE_LIMIT_MESSAGES_PER_HOUR` | `0` | Stuendliches Limit pro Benutzer |
| `RATE_LIMIT_TOKENS_PER_DAY` | `500000` | Globales taegliches Token-Kontingent (0 = unbegrenzt) |
| `RATE_LIMIT_DAILY_BUDGET_USD` | `5` | Taegliche Ausgabenobergrenze in USD (0 = unbegrenzt) |
| `RATE_LIMIT_MONTHLY_BUDGET_USD` | `100` | Monatliche Ausgabenobergrenze in USD (0 = unbegrenzt) |

### Sicherheit

| Variable | Standard | Beschreibung |
|----------|----------|-------------|
| `JWT_SECRET` | (nicht gesetzt) | Optionales Geheimnis fuer interne Systemauth und JWT-/Session-Flows. Generieren mit `openssl rand -hex 64` |
| `REQUIRE_MFA` | `false` | Multi-Faktor-Authentifizierung erfordern |
| `BROWSER_HEADLESS` | `true` | Browser-Automatisierung im Headless-Modus ausfuehren |
| `BROWSER_MAX_CONCURRENT` | `5` | Maximale gleichzeitige Browser-Sitzungen |

---

## Tools

Der Agent verfuegt ueber mehr als 40 integrierte Tools, organisiert nach Kategorie:

### Dateioperationen
| Tool | Beschreibung |
|------|-------------|
| `file_read` | Dateien lesen mit Zeilennummern, Offset/Limit-Paginierung (512KB-Limit) |
| `file_write` | Dateien erstellen oder ueberschreiben (256KB-Limit, erstellt Verzeichnisse automatisch) |
| `file_edit` | Suchen-und-Ersetzen-Bearbeitung mit Eindeutigkeitspruefung |
| `file_delete` | Eine einzelne Datei loeschen |
| `file_rename` | Dateien innerhalb des Projekts umbenennen oder verschieben |
| `file_delete_directory` | Rekursive Verzeichnisloeschung (50-Dateien-Sicherheitsgrenze) |

### Suche
| Tool | Beschreibung |
|------|-------------|
| `glob_search` | Dateien nach Glob-Muster finden (max. 50 Ergebnisse) |
| `grep_search` | Regex-Inhaltssuche ueber Dateien (max. 20 Treffer) |
| `list_directory` | Verzeichnislisting mit Dateigroessen |
| `code_search` | Semantische/Vektorsuche via RAG -- natuerlichsprachliche Abfragen |
| `memory_search` | Persistenten sichtbaren Konversationsspeicher durchsuchen |

### Strada Code-Generierung
| Tool | Beschreibung |
|------|-------------|
| `strada_analyze_project` | Vollstaendiger C#-Projekt-Scan -- Module, Systeme, Komponenten, Services |
| `strada_create_module` | Vollstaendiges Modul-Geruest generieren (`.asmdef`, Konfiguration, Verzeichnisse) |
| `strada_create_component` | ECS-Komponentenstrukturen mit Felddefinitionen generieren |
| `strada_create_mediator` | `EntityMediator<TView>` mit Komponentenbindungen generieren |
| `strada_create_system` | `SystemBase`/`JobSystemBase`/`BurstSystem` generieren |

### Git
| Tool | Beschreibung |
|------|-------------|
| `git_status` | Arbeitsbaum-Status |
| `git_diff` | Aenderungen anzeigen |
| `git_log` | Commit-Verlauf |
| `git_commit` | Staging und Commit |
| `git_push` | Zum Remote pushen |
| `git_branch` | Branches auflisten, erstellen oder auschecken |
| `git_stash` | Stash erstellen, anwenden, auflisten oder verwerfen |

### .NET / Unity
| Tool | Beschreibung |
|------|-------------|
| `dotnet_build` | `dotnet build` ausfuehren, MSBuild-Fehler in strukturierte Ausgabe parsen |
| `dotnet_test` | `dotnet test` ausfuehren, Bestanden/Fehlgeschlagen/Uebersprungen-Ergebnisse parsen |

### Agenten-Interaktion
| Tool | Beschreibung |
|------|-------------|
| `ask_user` | Kein normales Worker-Action-Tool; wird nur dann user-facing, wenn `clarification-review` es als wirklich notwendig freigibt |
| `show_plan` | Kein normales Worker-Action-Tool; wird nur dann als Plan-Review-Turn gezeigt, wenn der Benutzer den Plan ausdruecklich zuerst sehen wollte |
| `switch_personality` | Wechselt die Agenten-Persoenlichkeit zur Laufzeit (casual/formal/minimal/default) |

### Sonstiges
| Tool | Beschreibung |
|------|-------------|
| `shell_exec` | Shell-Befehle ausfuehren (30s Timeout, Sperrliste fuer gefaehrliche Befehle) |
| `code_quality` | Code-Qualitaetsanalyse pro Datei oder pro Projekt |
| `rag_index` | Inkrementelle oder vollstaendige Projekt-Neuindizierung ausloesen |

---

## Chat-Befehle

Slash-Befehle, die in allen Chat-Kanaelen verfuegbar sind:

| Befehl | Beschreibung |
|--------|-------------|
| `/daemon` | Daemon-Status anzeigen |
| `/daemon start` | Daemon-Heartbeat-Schleife starten |
| `/daemon stop` | Daemon-Heartbeat-Schleife stoppen |
| `/daemon triggers` | Aktive Ausloeser anzeigen |
| `/agent` | Agent-Core-Status anzeigen |
| `/routing` | Routing-Status und Preset anzeigen |
| `/routing preset <name>` | Routing-Preset wechseln (budget/balanced/performance) |
| `/routing info` | Letzte Routing-Entscheidungen, Laufzeit-Ausfuehrungsspuren, Phase-Outcomes, adaptive phase scores und die aktuellen identity-scoped Runtime-Self-Improvement-Telemetrien fuer das aktive Projekt anzeigen, inklusive verifier clean rate, rollback pressure, retry count, token-cost telemetry, provider catalog freshness, official alignment / capability drift und artifact promotion telemetry |

---

## RAG-Pipeline

Die RAG-Pipeline (Retrieval-Augmented Generation) indiziert Ihren C#-Quellcode fuer die semantische Suche.

**Indizierungsablauf:**
1. Scannt `**/*.cs`-Dateien in Ihrem Unity-Projekt
2. Zerlegt Code strukturell -- Datei-Header, Klassen, Methoden, Konstruktoren
3. Generiert Embeddings ueber den konfigurierten Anbieter -- OpenAI (`text-embedding-3-small`), Gemini (`gemini-embedding-2-preview` mit Matryoshka-Dimensionen 128-3072), Mistral, Ollama oder andere. Steuern Sie die Ausgabegroesse mit `EMBEDDING_DIMENSIONS`.
4. Speichert Vektoren im HNSW-Index fuer schnelle approximative Naechste-Nachbar-Suche
5. Laeuft automatisch beim Start (im Hintergrund, nicht-blockierend)

**Suchablauf:**
1. Die Abfrage wird mit demselben Anbieter eingebettet
2. Die HNSW-Suche liefert `topK * 3` Kandidaten
3. Reranker bewertet: Vektorsimilaritaet (60%) + Schluesselwort-Uebereinstimmung (25%) + Strukturbonus (15%)
4. Die besten 6 Ergebnisse (ueber Score 0.2) werden in den LLM-Kontext eingefuegt

**Hinweis:** Die RAG-Pipeline unterstuetzt derzeit nur C#-Dateien. Der Chunker ist C#-spezifisch.

---

## Kanal-Funktionen

| Funktion | Web | Telegram | Discord | Slack | CLI |
|----------|-----|----------|---------|-------|-----|
| Textnachrichten | Ja | Ja | Ja | Ja | Ja |
| Medienanhänge | Ja (base64) | Ja (Foto/Dok/Video/Sprache) | Ja (beliebiger Anhang) | Ja (Datei-Download) | Nein |
| Vision (Bild→LLM) | Ja | Ja | Ja | Ja | Nein |
| Streaming (In-Place-Bearbeitung) | Ja | Ja | Ja | Ja | Ja |
| Tipp-Anzeige | Ja | Ja | Ja | Nein | Nein |
| Bestaetigungsdialoge | Ja (Modal) | Ja (Inline-Tastatur) | Ja (Buttons) | Ja (Block Kit) | Ja (Readline) |
| Thread-Unterstuetzung | Nein | Nein | Ja | Ja | Nein |
| Ratenbegrenzer (ausgehend) | Ja (pro Sitzung) | Nein | Ja (Token Bucket) | Ja (4-stufiges Schiebefenster) | Nein |

### Streaming

Alle Kanaele implementieren In-Place-Streaming. Die Antwort des Agenten erscheint progressiv, waehrend das LLM sie generiert. Updates werden plattformspezifisch gedrosselt, um Ratenlimits zu vermeiden (Discord: 1/Sek., Slack: 2/Sek.).

### Authentifizierung

- **Telegram**: Standardmaessig alles blockiert. `ALLOWED_TELEGRAM_USER_IDS` muss gesetzt werden.
- **Discord**: Standardmaessig alles blockiert. `ALLOWED_DISCORD_USER_IDS` oder `ALLOWED_DISCORD_ROLE_IDS` muss gesetzt werden.
- **Slack**: **Standardmaessig offen.** Wenn `ALLOWED_SLACK_USER_IDS` leer ist, kann jeder Slack-Benutzer auf den Bot zugreifen. Setzen Sie die Erlaubnisliste fuer die Produktion.
- **Teams**: Standardmaessig alles blockiert. `TEAMS_ALLOWED_USER_IDS` oder `TEAMS_ALLOW_OPEN_ACCESS=true` setzen.

---

## Sicherheit

### Schicht 1: Kanal-Authentifizierung
Plattformspezifische Erlaubnislisten, die beim Nachrichteneingang geprueft werden (vor jeder Verarbeitung).

### Schicht 2: Ratenbegrenzung
Pro-Benutzer-Schiebefenster (Minute/Stunde) + globale taegliche/monatliche Token- und USD-Budget-Obergrenzen.

### Schicht 3: Pfadschutz
Jede Dateioperation loest Symlinks auf und validiert, dass der Pfad innerhalb des Projektstammverzeichnisses bleibt. Ueber 30 sensible Muster werden blockiert (`.env`, `.git/credentials`, SSH-Schluessel, Zertifikate, `node_modules/`).

### Schicht 4: Mediensicherheit
Alle Medienanhänge werden vor der Verarbeitung validiert: MIME-Allowlist, typspezifische Groessenlimits (20 MB Bild, 50 MB Video, 25 MB Audio, 10 MB Dokument), Magic-Bytes-Verifizierung und SSRF-Schutz bei Download-URLs.

### Schicht 5: Geheimnis-Bereinigung
24 Regex-Muster erkennen und maskieren Anmeldeinformationen in allen Tool-Ausgaben, bevor sie das LLM erreichen. Abgedeckt: OpenAI-Schluessel, GitHub-Tokens, Slack-/Discord-/Telegram-Tokens, AWS-Schluessel, JWTs, Bearer-Auth, PEM-Schluessel, Datenbank-URLs und generische Geheimnis-Muster.

### Schicht 6: Nur-Lesen-Modus
Wenn `READ_ONLY_MODE=true`, werden 23 Schreib-Tools vollstaendig aus der Tool-Liste des Agenten entfernt -- das LLM kann nicht einmal versuchen, sie aufzurufen.

### Schicht 7: Operationsbestaetigung
Schreiboperationen (Dateischreibvorgaenge, Git-Commits, Shell-Ausfuehrung) koennen eine Benutzerbestaetigung ueber die interaktive Oberflaeche des Kanals erfordern (Buttons, Inline-Tastaturen, Text-Eingabeaufforderungen).

### Schicht 8: Tool-Ausgabe-Bereinigung
Alle Tool-Ergebnisse werden auf 8192 Zeichen begrenzt und vor der Rueckgabe an das LLM auf API-Schluessel-Muster geprueft.

### Schicht 9: RBAC (intern)
5 Rollen (Superadmin, Admin, Entwickler, Betrachter, Service) mit einer Berechtigungsmatrix fuer 9 Ressourcentypen. Die Richtlinien-Engine unterstuetzt zeit-, IP- und benutzerdefinierte Bedingungen.

### Schicht 10: Daemon-Sicherheit
`DaemonSecurityPolicy` erzwingt Tool-spezifische Genehmigungsanforderungen fuer Daemon-ausgeloeste Operationen. Schreib-Tools erfordern eine ausdrueckliche Benutzergenehmigung ueber die `ApprovalQueue` vor der Ausfuehrung.

---

## Dashboard und Monitoring

### HTTP-Dashboard (`DASHBOARD_ENABLED=true`)
Erreichbar unter `http://localhost:3100` (nur Localhost). Zeigt: Betriebszeit, Nachrichtenanzahl, Token-Verbrauch, aktive Sitzungen, Tool-Nutzungstabelle, Sicherheitsstatistiken. Automatische Aktualisierung alle 3 Sekunden.

### Health-Endpunkte
- `GET /health` -- Liveness-Probe (`{"status":"ok"}`)
- `GET /ready` -- Tiefgehende Bereitschaftspruefung: prueft Speicher und Kanal-Gesundheit. Gibt 200 (bereit), 207 (eingeschraenkt) oder 503 (nicht bereit) zurueck

### Prometheus (`ENABLE_PROMETHEUS=true`)
Metriken unter `http://localhost:9090/metrics`. Zaehler fuer Nachrichten, Tool-Aufrufe, Tokens. Histogramme fuer Anfragedauer, Tool-Dauer, LLM-Latenz. Standard-Node.js-Metriken (CPU, Heap, GC, Event Loop).

### WebSocket-Dashboard (`ENABLE_WEBSOCKET_DASHBOARD=true`)
Echtzeit-Metriken werden jede Sekunde gepusht. Unterstuetzt authentifizierte Verbindungen, Heartbeat-Ueberwachung sowie von der Anwendung registrierte Befehls- und Benachrichtigungs-Handler. Wenn `WEBSOCKET_DASHBOARD_AUTH_TOKEN` gesetzt ist, verwenden Sie dieses Bearer-Token; andernfalls bootstrappt das Same-Origin-Dashboard automatisch ein prozessgebundenes Token.

### Metrik-System
`MetricsStorage` (SQLite) zeichnet Aufgabenabschlussrate, Iterationszaehler, Tool-Nutzung und Musterwiederverwendung auf. `MetricsRecorder` erfasst Metriken pro Sitzung. Der `metrics`-CLI-Befehl zeigt historische Metriken an.

---

## Deployment

### Docker

```bash
docker-compose up -d
```

Die `docker-compose.yml` beinhaltet die Anwendung, den Monitoring-Stack und den Nginx-Reverse-Proxy.

Nginx veroeffentlicht das Portal nur mit einem Passwort, das Sie zuerst anlegen (ohne dieses startet Nginx nicht; bestehende Installationen brauchen den Schritt beim Upgrade): siehe die [Deployment-Anleitung](docs/deployment/docker-compose.md#portal-password).

### Daemon-Modus

```bash
# 24/7 autonomer Betrieb mit Heartbeat-Schleife und proaktiven Ausloesern
node dist/index.js daemon --channel web

# Automatischer Neustart bei Absturz mit exponentiellem Backoff (1s bis 60s, bis zu 10 Neustarts)
node dist/index.js daemon --channel telegram
```

### Produktions-Checkliste

- [ ] `NODE_ENV=production` setzen
- [ ] `LOG_LEVEL=warn` oder `error` setzen
- [ ] `RATE_LIMIT_ENABLED=true` mit Budget-Obergrenzen konfigurieren
- [ ] Kanal-Erlaubnislisten setzen (besonders Slack -- standardmaessig offen)
- [ ] `READ_ONLY_MODE=true` setzen, wenn nur sichere Erkundung gewuenscht ist
- [ ] `DASHBOARD_ENABLED=true` fuer Monitoring aktivieren
- [ ] `ENABLE_PROMETHEUS=true` fuer Metrik-Erfassung aktivieren
- [ ] Einen starken `JWT_SECRET` generieren
- [ ] Daemon-Budget-Limits konfigurieren (`RATE_LIMIT_DAILY_BUDGET_USD`)

---

## Testen

```bash
npm test                         # Standard-Komplettsuite (fuer Stabilitaet in Batches)
npm run test:watch               # Watch-Modus
npm test -- --coverage           # Mit Coverage
npm test -- src/agents/tools/file-read.test.ts  # Einzelne Datei / gezielter Durchlauf
npm test -- src/dashboard/prometheus.test.ts    # Gezielte Suite ueber den Standard-Runner
LOCAL_SERVER_TESTS=1 npm test -- src/dashboard/prometheus.test.ts src/dashboard/websocket-server.test.ts
npm run sync:check -- --core-path /path/to/Strada.Core  # Strada.Core-API-Drift validieren
npm run test:file-build-flow     # Opt-in lokaler .NET-Integrationsfluss
npm run test:unity-fixture       # Opt-in lokaler Unity-Compile/Test-Fixture-Flow
npm run test:hnsw-perf           # Opt-in HNSW-Benchmark / Recall-Suite
npm run test:portal              # Web-Portal-Smoke-Tests
npm run typecheck                # TypeScript-Typpruefung
npm run lint                     # ESLint
```

Hinweise:
- `npm test` verwendet einen batch-basierten Vitest-Runner mit Fork-Workern, um den frueheren Full-Suite-OOM-Pfad zu vermeiden.
- Dashboard-Tests mit echtem Socket-Binding werden standardmaessig uebersprungen; fuer lokale Verifikation `LOCAL_SERVER_TESTS=1` setzen.
- `sync:check` validiert das Strada.Core-Wissen von Strada.Brain gegen einen echten Checkout; CI erzwingt dies mit `--max-drift-score 0`.
- `test:file-build-flow`, `test:unity-fixture` und `test:hnsw-perf` sind bewusst opt-in, weil sie lokale Build-Tools, einen lizenzierten Unity-Editor oder benchmarklastige Lasten brauchen.
- `test:unity-fixture` kann trotz korrektem generiertem Code fehlschlagen, wenn die lokale Unity-Batchmode-/Lizenzumgebung instabil ist.

---

## Projektstruktur

```
src/
  index.ts              # CLI-Einstiegspunkt (Commander.js)
  core/
    bootstrap.ts              # Vollstaendige Initialisierungssequenz -- delegiert an Hilfsmodule
    bootstrap-channels.ts     # Kanal-Initialisierungslogik
    bootstrap-memory.ts       # Speicher-Subsystem-Initialisierung
    bootstrap-providers.ts    # LLM-Provider-Initialisierung
    bootstrap-wiring.ts       # Service-Verdrahtung und Abhaengigkeitsinjektion
    bootstrap-stages.ts       # Re-Exporte aus bootstrap-stages/-Verzeichnis
    bootstrap-stages/
      bootstrap-stages-types.ts # Gemeinsame Typen fuer Bootstrap-Phasen
      stage-agents.ts           # Agenten-Subsystem-Initialisierungsphase
      stage-daemon.ts           # Daemon-Subsystem-Initialisierungsphase
      stage-finalization.ts     # Abschliessende Startpruefungen und Bereitschaft
      stage-goals.ts            # Ziel-Subsystem-Initialisierungsphase
      stage-knowledge.ts        # Wissens-/RAG-Initialisierungsphase
      stage-providers.ts        # Provider-Initialisierungsphase
      stage-runtime.ts          # Laufzeit-Services-Initialisierungsphase
      index.ts                  # Barrel-Re-Export
    event-bus.ts              # TypedEventBus fuer entkoppelte ereignisgesteuerte Kommunikation
    tool-registry.ts          # Tool-Instanziierung und -Registrierung
  agents/
    orchestrator.ts                    # PAOR-Agentenschleife, Sitzungsverwaltung, Streaming
    orchestrator-clarification.ts      # Klaerungsfluss-Behandlung
    orchestrator-context-builder.ts    # Konversationskontext-Zusammenstellung
    orchestrator-interaction-policy.ts # Interaktionsrichtlinien-Durchsetzung
    orchestrator-phase-telemetry.ts    # Phasen-Telemetrie und Metriken
    orchestrator-runtime-utils.ts      # Laufzeit-Hilfsfunktionen
    orchestrator-session-persistence.ts # Sitzungs-Speicher-/Wiederherstellungslogik
    orchestrator-supervisor-routing.ts  # Supervisor-Delegations-Routing
    orchestrator-text-utils.ts          # Textverarbeitungs-Helfer
    agent-state.ts      # Phasen-Zustandsmaschine (Planen/Handeln/Beobachten/Reflektieren)
    paor-prompts.ts     # Phasenbewusste Prompt-Builder
    instinct-retriever.ts # Proaktiver Abruf gelernter Muster
    failure-classifier.ts # Fehlerkategorisierung und Auto-Neuplanungs-Trigger
    autonomy/           # Fehlerwiederherstellung, Aufgabenplanung, Selbstverifizierung
    context/            # System-Prompt (Strada.Core-Wissensbasis)
    providers/          # Claude, OpenAI, Ollama, DeepSeek, Kimi, Qwen, MiniMax, Groq + weitere
    tools/              # 40+ Tool-Implementierungen plus Control-Plane-Interaktions-Turns (ask_user, show_plan, switch_personality, ...)
    soul/               # SOUL.md-Persoenlichkeitslader mit Hot-Reload und kanalspezifischen Overrides
    plugins/            # Externer Plugin-Loader
    multi/
      agent-manager.ts         # Multi-Agent-Lebenszyklus und Sitzungsisolation
      agent-budget-tracker.ts  # Agentbasiertes Budget-Tracking
      agent-registry.ts        # Zentrale Registrierung aktiver Agenten
      delegation/
        delegation-manager.ts  # Delegations-Lebenszyklus-Verwaltung
        delegation-tool.ts     # Agenten-seitige Delegations-Schnittstelle
        tier-router.ts         # 4-stufiges Aufgaben-Routing
  profiles/             # Persoenlichkeitsprofile: casual.md, formal.md, minimal.md
  channels/
    telegram/           # Grammy-basierter Bot
    discord/            # discord.js-Bot mit Slash-Befehlen
    slack/              # Slack Bolt (Socket-Modus) mit Block Kit
    teams/              # Bot-Framework-Kanal (CloudAdapter)
    web/                # Express + WebSocket Web-Kanal
    cli/                # Readline-REPL
  web-portal/           # React + Vite Chat-UI (Dunkel-/Hell-Theme, Datei-Upload, Streaming, Dashboard-Tab, Seitenpanel)
  memory/
    file-memory-manager.ts   # Altes Backend: JSON + TF-IDF (Fallback)
    unified/
      agentdb-memory.ts        # Aktives Backend: SQLite + HNSW, 3-stufiges Auto-Tiering
      agentdb-sqlite.ts        # SQLite-Operationen und Abfrage-Helfer
      agentdb-vector.ts        # HNSW-Vektorindex-Operationen
      agentdb-tiering.ts       # 3-stufige Auto-Tiering-Logik
      agentdb-retrieval.ts     # Speicher-Abruf und -Suche
      agentdb-time.ts          # Zeitbasierter Verfall und Bewertung
      agentdb-adapter.ts       # IMemoryManager-Adapter fuer AgentDBMemory
      user-profile-store.ts    # Benutzerprofil-Persistenz
      session-summarizer.ts    # Sitzungszusammenfassung-Generierung
      task-execution-store.ts  # Aufgabenausfuehrungs-Verlaufsspeicher
      hnsw-write-mutex.ts      # HNSW-Schreib-Mutex fuer gleichzeitige Zugriffe
      sqlite-pragmas.ts        # SQLite-PRAGMA-Konfiguration
      migration.ts             # Legacy FileMemoryManager -> AgentDB-Migration
      consolidation-engine.ts  # Leerlauf-Konsolidierung mit HNSW-Clustering
      consolidation-types.ts   # Konsolidierungs-Typdefinitionen und -Interfaces
    decay/                    # Exponentielles Gedaechtnisverfall-System
  rag/
    rag-pipeline.ts     # Index + Suche + Format-Orchestrierung
    chunker.ts          # C#-spezifisches strukturelles Chunking
    hnsw/               # HNSW-Vektorspeicher (hnswlib-node)
    embeddings/         # OpenAI- und Ollama-Embedding-Anbieter
    reranker.ts         # Gewichtetes Reranking (Vektor + Schluesselwort + Struktur)
  learning/
    pipeline/
      learning-pipeline.ts  # Mustererkennung, Instinkt-Erstellung, Evolutionsvorschlaege
      learning-queue.ts     # Serieller Async-Prozessor fuer ereignisgesteuertes Lernen
      embedding-queue.ts    # Begrenzte asynchrone Embedding-Generierung
    scoring/
      confidence-scorer.ts  # Hybride gewichtete Konfidenz (5 Faktoren), Elo, Wilson-Intervalle
    matching/
      pattern-matcher.ts    # Schluesselwort- + semantischer Musterabgleich
    hooks/
      error-learning-hooks.ts  # Fehler-/Loesungs-Erfassungs-Hooks
    storage/
      learning-storage.ts  # SQLite-Speicher fuer Instinkte, Trajektorien, Muster
      migrations/          # Schema-Migrationen (sitzungsuebergreifende Herkunft)
    chains/
      chain-detector.ts    # Erkennung wiederkehrender Tool-Sequenzen
      chain-synthesizer.ts # LLM-basierte Generierung zusammengesetzter Tools
      composite-tool.ts    # Ausfuehrbares zusammengesetztes Tool
      chain-validator.ts   # Validierung nach Synthese, Laufzeit-Feedback
      chain-manager.ts     # Vollstaendiger Lebenszyklus-Orchestrator
  goals/
    goal-decomposer.ts  # DAG-basierte Zielzerlegung (proaktiv + reaktiv)
    goal-executor.ts    # Wellenbasierte parallele Ausfuehrung mit Fehlerbudgets
    goal-validator.ts   # Kahn-Algorithmus DAG-Zykluserkennung
    goal-storage.ts     # SQLite-Persistenz fuer Zielbaeume
    goal-progress.ts    # Fortschrittsverfolgung und -berichterstattung
    goal-resume.ts      # Wiederaufnahme unterbrochener Zielbaeume nach Neustart
    goal-renderer.ts    # Zielbaum-Visualisierung
  daemon/
    heartbeat-loop.ts   # Kern-Tick-Auswertungs-Ausloeser-Schleife
    trigger-registry.ts # Ausloeser-Registrierung und -Lebenszyklus
    daemon-storage.ts   # SQLite-Persistenz fuer Daemon-Zustand
    daemon-events.ts    # Typisierte Ereignisdefinitionen fuer Daemon-Subsystem
    daemon-cli.ts       # CLI-Befehle fuer Daemon-Verwaltung
    budget/
      budget-tracker.ts # Taegliches USD-Budget-Tracking
    resilience/
      circuit-breaker.ts # Circuit Breaker pro Ausloeser mit exponentiellem Backoff
    security/
      daemon-security-policy.ts  # Tool-Genehmigungsanforderungen fuer Daemon
      approval-queue.ts          # Genehmigungswarteschlange mit Ablaufzeit
    dedup/
      trigger-deduplicator.ts    # Inhalts- + Cooldown-Deduplizierung
    triggers/
      cron-trigger.ts        # Cron-Ausdruck-Planung
      file-watch-trigger.ts  # Dateisystem-Aenderungsueberwachung
      checklist-trigger.ts   # Faellige Checklisten-Eintraege
      webhook-trigger.ts     # HTTP-POST-Webhook-Endpunkt
      deploy-trigger.ts      # Deployment-Ausloeser mit Genehmigungsgate
    deployment/
      deployment-executor.ts # Deployment-Ausfuehrung mit Rollback
      readiness-checker.ts   # Deployment-Voraussetzungspruefung
    reporting/
      notification-router.ts # Dringlichkeitsbasierte Benachrichtigungsweiterleitung
      digest-reporter.ts     # Periodische Zusammenfassungsgenerierung
      digest-formatter.ts    # Zusammenfassungsberichte fuer Kanaele formatieren
      quiet-hours.ts         # Nicht-kritische Benachrichtigungspufferung
  identity/
    identity-state.ts   # Persistente Agentenidentitaet (UUID, Startzaehler, Betriebszeit)
    crash-recovery.ts   # Absturzerkennung und Wiederherstellungskontext
  tasks/
    task-manager.ts     # Aufgaben-Lebenszyklus-Verwaltung
    task-storage.ts     # SQLite-Aufgabenpersistenz
    background-executor.ts # Hintergrund-Aufgabenausfuehrung mit Zielintegration
    message-router.ts   # Nachrichtenweiterleitung zum Orchestrator
    command-detector.ts # Slash-Befehl-Erkennung
    command-handler.ts  # Befehlsausfuehrung
  metrics/
    metrics-storage.ts  # SQLite-Metrik-Speicher
    metrics-recorder.ts # Metrik-Erfassung pro Sitzung
    metrics-cli.ts      # CLI-Befehl zur Metrikanzeige
  utils/
    media-processor.ts  # Medien-Download, Validierung (MIME/Groesse/Magic Bytes), SSRF-Schutz
  skills/
    types.ts                  # SkillManifest, SkillEntry, SkillStatus, RegistryEntry-Typen
    skill-loader.ts           # 3-stufige Skill-Erkennung (bundled / managed / workspace)
    skill-gating.ts           # Voraussetzungs-Gate-Pruefungen (bins, env, config, Skill-Abhaengigkeiten)
    skill-config.ts           # Aktivieren/Deaktivieren-Persistenz pro Skill (skills.json)
    skill-env-injector.ts     # Injiziert Skill-Umgebungsvariablen in process.env bei Aktivierung
    skill-manager.ts          # Uebergeordneter Lebenszyklus: Laden, Aktivieren, Deaktivieren, Installieren, Entfernen
    skill-cli.ts              # `strada skill`-Unterbefehle (install, list, update, search, info, ...)
    skill-registry-client.ts  # Ruft den entfernten JSON-Registry-Index ab und durchsucht ihn
    frontmatter-parser.ts     # YAML-Frontmatter-Extraktion aus SKILL.md-Dateien
  security/             # Auth, RBAC, Pfadschutz, Ratenbegrenzer, Geheimnis-Bereinigung
  intelligence/         # C#-Parsing, Projektanalyse, Code-Qualitaet
  dashboard/            # HTTP-, WebSocket-, Prometheus-Dashboards
  config/               # Zod-validierte Umgebungskonfiguration
  validation/           # Eingabevalidierungsschemas
```

---

## Mitwirken

Siehe [CONTRIBUTING.md](CONTRIBUTING.md) fuer Entwicklungs-Setup, Code-Konventionen und PR-Richtlinien.

Siehe den [Skill-Authoring-Guide](CONTRIBUTING.md#creating-a-skill), um eigene Skills zu erstellen und zu veroeffentlichen.

Siehe [AGENTS.md](AGENTS.md) fuer detaillierte Codierungskonventionen, Architekturmuster und agentspezifische Richtlinien fuer die Arbeit mit KI-Coding-Assistenten in diesem Repository.

Siehe [CHANGELOG.md](CHANGELOG.md) fuer Versionsgeschichte und Breaking Changes.

---

## Lizenz

MIT-Lizenz - siehe [LICENSE](LICENSE) fuer Details.
