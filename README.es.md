<p align="center">
  <img src="icon/strada-brain-icon.png" alt="Logo de Strada.Brain" width="200"/>
</p>

<h1 align="center">Strada.Brain</h1>

<p align="center">
  <strong>Agente de Desarrollo con IA para Proyectos Unity 6 / Strada.Core</strong><br/>
  <em>Solo proyectos Unity 6 (&ge; 6000.0.0f1) &mdash; la superficie Unity en vivo (lecturas de consola, builds de Unity, veredictos de playthrough) necesita Strada.MCP y un editor de Unity en la maquina que lo ejecuta. Consulta <a href="README.md#supported-project-matrix">Supported project matrix</a>; <code>strada doctor</code> comprueba cada fila y nombra lo que falta.</em><br/>
  Un agente de programacion autonomo que se conecta a un dashboard web, Telegram, Discord, Slack o tu terminal &mdash; lee tu codigo fuente, escribe codigo, ejecuta builds, aprende de sus errores y opera de forma autonoma con un bucle daemon 24/7. Ahora con orquestacion multi-agente, delegacion de tareas, consolidacion de memoria, un subsistema de despliegue con puertas de aprobacion, comparticion de medios con soporte de vision LLM, un sistema de personalidad configurable via SOUL.md, control-plane clarification review, enrutamiento inteligente multi-proveedor con conmutacion dinamica segun tarea, verificacion de consenso basada en confianza, un Agent Core autonomo con bucle de razonamiento OODA e integracion con Strada.MCP.
</p>

> Nota de traduccion: Para el comportamiento actual en runtime, los valores por defecto de variables de entorno y la semantica de seguridad, la fuente canonica es [README.md](README.md). Este archivo es una traduccion de ese documento.

<p align="center">
  <img src="https://img.shields.io/badge/TypeScript-5.7-blue?style=flat-square&logo=typescript" alt="TypeScript">
  <img src="https://img.shields.io/badge/Node.js-%3E%3D20-green?style=flat-square&logo=node.js" alt="Node.js">
  <img src="https://img.shields.io/badge/tests-4527%2B-brightgreen?style=flat-square" alt="Pruebas">
  <img src="https://img.shields.io/badge/license-MIT-blue?style=flat-square" alt="Licencia">
</p>

<p align="center">
  <a href="README.md">English</a> |
  <a href="README.tr.md">T&uuml;rk&ccedil;e</a> |
  <a href="README.zh.md">&#20013;&#25991;</a> |
  <a href="README.ja.md">&#26085;&#26412;&#35486;</a> |
  <a href="README.ko.md">&#54620;&#44397;&#50612;</a> |
  <a href="README.de.md">Deutsch</a> |
  <strong>Espa&ntilde;ol</strong> |
  <a href="README.fr.md">Fran&ccedil;ais</a>
</p>

---

## Que es esto?

Strada.Brain es un agente de IA con el que hablas a traves de un canal de chat. Describes lo que quieres -- "crea un nuevo sistema ECS para movimiento del jugador" o "encuentra todos los componentes que usan health" -- y el agente lee tu proyecto C#, escribe el codigo, ejecuta `dotnet build`, corrige errores automaticamente y te envia el resultado.

Tiene memoria persistente respaldada por SQLite + vectores HNSW, aprende de errores pasados usando puntuacion de confianza hibrida ponderada, descompone objetivos complejos en ejecucion paralela de DAGs, sintetiza automaticamente cadenas de herramientas multiples con saga rollback y puede ejecutarse como un daemon 24/7 con disparadores proactivos. Soporta orquestacion multi-agente con aislamiento de sesion por canal, delegacion jerarquica de tareas entre niveles de agentes, consolidacion automatica de memoria, un subsistema de despliegue con puertas de aprobacion humana y proteccion de disyuntor, y un portal web glassmorphism moderno con componentes Magic UI (shadcn/ui + 21st.dev) con metricas animadas, transiciones de desenfoque y un centro de notificaciones persistente.

Nuevo en esta version: Strada.Brain ahora incluye un **Agent Core** -- un motor de razonamiento OODA autonomo que observa el entorno (cambios de archivos, estado de git, resultados de compilacion), razona sobre prioridades usando patrones aprendidos y actua proactivamente. El sistema de **enrutamiento multi-proveedor** selecciona dinamicamente el mejor proveedor de IA para cada tipo de tarea (planificacion, generacion de codigo, depuracion, revision) con presets configurables (budget/balanced/performance). Un sistema de **consenso basado en confianza** consulta automaticamente a un segundo proveedor cuando la confianza del agente es baja, previniendo errores en operaciones criticas. Todas las caracteristicas degradan de forma controlada -- con un solo proveedor, el sistema funciona de forma identica a antes sin ninguna sobrecarga.

**Esto no es una biblioteca ni una API.** Es una aplicacion independiente que ejecutas. Se conecta a tu plataforma de chat, lee tu proyecto Unity en disco y opera de forma autonoma dentro de los limites que configures.

---

## Inicio Rapido

### Requisitos Previos

- **Node.js 20.19+** (o **22.12+**) — si Node.js no esta instalado, el lanzador ofrecera descargar una copia portatil automaticamente (solo Windows, descarga unica de ~30 MB, almacenada en `%LOCALAPPDATA%\Strada\node`). Tambien puedes apuntar a un binario personalizado con `STRADA_NODE_PATH`.
- Al menos una credencial compatible de proveedor de IA (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY`, etc.), un token de suscripcion Claude (`ANTHROPIC_AUTH_MODE=claude-subscription` + `ANTHROPIC_AUTH_TOKEN`), una sesion de suscripcion OpenAI ChatGPT/Codex (`OPENAI_AUTH_MODE=chatgpt-subscription`) o una `PROVIDER_CHAIN` solo con `ollama`
- Un **proyecto Unity** (la ruta que le das al agente). Strada.Core se recomienda para una ayuda totalmente consciente del framework.

### 1. Instalacion

```bash
# Clona desde el codigo fuente (la via canonica por ahora)
git clone https://github.com/okandemirel/Strada.Brain.git Strada.Brain

# No hace falta `cd`: usa el checkout directamente desde la carpeta padre
./Strada.Brain/strada install-command
./Strada.Brain/strada setup

# Opcional si prefieres comandos mas cortos
cd Strada.Brain
```

```powershell
# Source checkout en Windows PowerShell
git clone https://github.com/okandemirel/Strada.Brain.git Strada.Brain
.\Strada.Brain\strada.ps1 install-command
.\Strada.Brain\strada.ps1 setup
```

> **Nota de Windows**: Si PowerShell bloquea `.\strada.ps1` con un error de politica de ejecucion, use `strada.cmd` en su lugar (funciona tanto en CMD como en PowerShell sin cambios de politica):
> ```
> .\Strada.Brain\strada.cmd install-command
> .\Strada.Brain\strada.cmd setup
> ```
> O permita scripts locales: `Set-ExecutionPolicy -ExecutionPolicy RemoteSigned -Scope CurrentUser`
>
> Si ve `SyntaxError: Unexpected identifier 'pipefail'`, ejecuto `node strada` que intenta analizar el lanzador bash como JavaScript. Use `.\strada.cmd`, `.\strada.ps1` o `node strada.js` en su lugar.

Ejecuta todos los comandos `npm` desde la raiz del repositorio, la carpeta que contiene `package.json`. Si ves un error como `ENOENT ... /Strada/package.json`, estas un nivel por encima; entra primero en `Strada.Brain` o ejecuta `cd Strada.Brain && ...`.

`./strada` es el launcher canonico del source checkout. En el primer arranque prepara el checkout automaticamente, asi que el setup normal ya no necesita `npm link`.

> **No tienes Node.js? No hay problema.** En Windows, si `node` no se encuentra en el PATH del sistema, el lanzador (`strada.cmd` / `strada.ps1`) te ofrecera descargar un Node.js portatil automaticamente. El runtime portatil se almacena en `%LOCALAPPDATA%\Strada\node` y es usado exclusivamente por Strada — no modifica tu PATH del sistema ni interfiere con otras herramientas. Puedes omitir la solicitud e instalar Node.js por tu cuenta desde <https://nodejs.org>, o apuntar a cualquier binario existente con `set STRADA_NODE_PATH=C:\path\to\node.exe`.

Si omites `./strada install-command`, sigue usando `./Strada.Brain/strada ...` desde la carpeta padre o `./strada ...` desde la raiz del repositorio. Despues de instalarlo, `strada ...` funciona desde cualquier lugar.

`./strada install-command` tambien actualiza tu perfil de shell automaticamente para que los proximos terminales detecten `strada` sin editar PATH a mano.
En Windows usa `.\strada.ps1` desde el checkout. `install-command` escribe `strada.cmd` y `strada.ps1` en `%LOCALAPPDATA%\Strada\bin` y actualiza el PATH del usuario.

Si mas adelante quieres quitar el comando user-local, ejecuta `strada uninstall` (o `./strada uninstall` / `.\strada.ps1 uninstall` desde el checkout). Si anades `--purge-config`, Strada tambien elimina el runtime state bajo el runtime root activo, como `.env`, `.strada-memory` y logs, y en un source checkout los artefactos generados como `node_modules/`, `dist/`, `web-portal/node_modules` y `web-portal/dist`. Lista cada ruta antes de borrarla. En un source checkout pregunta primero (`--force` omite la pregunta) y nunca borra nada que git rastree (como el `HEARTBEAT.md` del checkout), los metadatos de git ni una carpeta a la que tu `.env` apunte fuera de la ubicacion por defecto de Strada. Si git no puede decir que rastrea (git no instalado, licencia de Xcode sin aceptar, un repositorio en el que git no confia), no se borra nada, se muestra el motivo que da git y el comando termina con un codigo de error. Cuando no se borro nada, imprime el comando para volver a ejecutarlo con el launcher del propio checkout, porque para entonces el comando `strada` ya no existe. El checkout del repositorio nunca se borra automaticamente.

`strada-brain` todavia no esta publicado en el registro publico de npm, por lo que `npm install -g strada-brain` devolvera `E404`. Hasta que exista una publicacion en npm, usa el flujo de checkout de codigo fuente mostrado arriba.

Cuando Strada se instale desde una version empaquetada de npm/tarball, guardara su configuracion de runtime en `~/.strada` (macOS/Linux) o en `%LOCALAPPDATA%\Strada` (Windows) en lugar de depender del directorio actual. Si necesitas otro app home, usa `STRADA_HOME=/ruta/personalizada`.

### 2. Configuracion

```bash
# Asistente de configuracion interactivo (terminal o navegador web)
./strada setup

# Salta el selector y abre directamente la superficie de setup que quieras
./strada setup --web
./strada setup --terminal
```

```powershell
# Source checkout en Windows PowerShell
.\strada.ps1 setup
.\strada.ps1 setup --web
.\strada.ps1 setup --terminal
```

Si `./strada setup --web` detecta una version de Node demasiado antigua para construir el portal completo, Strada mantiene la web como camino principal: si `nvm` esta disponible puede instalar una version compatible de Node con tu aprobacion y volver directamente al setup web; para ello ejecuta ese upgrade guiado dentro de un HOME temporal limpio para que las opciones incompatibles de npm `prefix` / `globalconfig` no bloqueen `nvm`. Si no, te guia al flujo de descarga/actualizacion. Si rechazas la actualizacion, Strada te pregunta explicitamente si deseas continuar con el setup de terminal.
En Windows, ese mismo flujo prefiere `nvm-windows`, luego `winget`, y solo despues la descarga directa de Node. El comando de rerun mostrado sera `.\strada.ps1 setup --web`.
Si Node 22 ya esta instalado en `nvm`, Strada reutiliza ese runtime en lugar de descargarlo otra vez. El flujo de setup web se abre en la URL local raiz y conserva esa misma URL cuando entrega el control a la aplicacion principal.
Ese primer arranque en el navegador tambien lleva una marca explicita de setup, para que incluso una pestana antigua en cache del portal vuelva al asistente en lugar de caer en una pagina muerta de "Not Found".
Si el primer handoff web coincide con el reinicio, Strada ahora reintenta ese arranque automaticamente. Una vez guardada la configuracion, Strada mantiene la pantalla de handoff en la misma URL hasta que la app principal este lista; no vuelvas a ejecutar el setup.

El asistente te pide la ruta de tu proyecto Unity, el acceso al proveedor de IA, el canal por defecto e idioma. `./strada setup` ahora prioriza **Navegador Web** por defecto; elige **Terminal** solo si quieres de forma explicita el flujo de texto mas rapido.
El setup de terminal acepta proveedores separados por comas en un solo prompt (p. ej. `kimi,deepseek`) para fallback u orquestacion multiagente, o puedes agregarlos uno a uno de forma interactiva. El bucle "¿Agregar otro?" solo aparece cuando se introduce un unico proveedor. La eleccion del proveedor de embeddings se mantiene separada.
Cuando OpenAI usa `chatgpt-subscription`, el setup valida la sesion local de Codex/ChatGPT antes de guardar. Las sesiones caducadas se rechazan en setup y tambien se reportan en `strada doctor`.
Cuando Claude usa `claude-subscription`, el setup espera un `ANTHROPIC_AUTH_TOKEN` generado despues de `claude auth login --claudeai` y `claude setup-token`, muestra una advertencia de que Anthropic documenta este flujo como limitado a Claude Code / Claude.ai y sigue exigiendo que el worker seleccionado pase preflight antes de guardar.
Cuando guardas el asistente web, Strada entrega el control a la aplicacion web principal en la misma URL para que un refresh durante la transicion no te deje en una pagina de setup muerta.
En esa primera transicion Strada tambien reaplica el turno de onboarding y la eleccion inicial de autonomia en la primera sesion de chat, para que la conversacion inicial y la pantalla de Settings reflejen de inmediato lo elegido en el asistente.
Si el primer mensaje real del chat es tecnico, Strada ahora empieza a resolverlo de inmediato y reduce el onboarding a como mucho una sola pregunta corta de seguimiento en lugar de abrir un formulario de intake.
El `UNITY_PROJECT_PATH` configurado es el alcance autoritativo del proyecto para el trabajo de codigo de Strada. Si el editor tiene abierto otro proyecto Unity, Strada puede mostrar una advertencia de mismatch al arrancar, pero no cambia silenciosamente fuera del proyecto elegido en el setup.
Los setups nuevos escriben ahora `MULTI_AGENT_ENABLED=true` y `TASK_DELEGATION_ENABLED=true` por defecto. Si quieres el camino legacy de agente unico, pon `MULTI_AGENT_ENABLED=false`; la delegacion no se inicializa mientras multi-agente este desactivado.
Si RAG esta activado pero no hay un proveedor de embeddings utilizable, el asistente ahora te deja avanzar hasta la revision; aun asi Save queda bloqueado hasta que elijas un proveedor de embeddings valido o desactives RAG.
> **Correccion de web setup en Windows:** Las versiones anteriores tenian un bug de separador de ruta que hacia que la pagina de web setup apareciera en blanco en Windows (todos los assets estaticos eran bloqueados por la proteccion de path traversal). Esto ya esta corregido — tanto `.\strada.ps1 setup --web` como el portal web en `127.0.0.1:3000` funcionan correctamente en Windows. Si antes tuvo que recurrir al setup por terminal en Windows, ahora se recomienda el web setup.

Despues del primer setup correcto, `./strada` sin subcomando se convierte en tu launcher inteligente:
- en el primer uso abre setup automaticamente si falta la config
- despues muestra un panel de terminal para elegir web, CLI, daemon, setup o doctor
Despues del setup, ejecuta una comprobacion de readiness antes de iniciar el agente:

```bash
# Desde el checkout fuente
./strada doctor

# O, despues de `./strada install-command`
strada doctor
```

En instalaciones git/source, `strada doctor` ya no trata un `dist/` ausente como error bloqueante si el launcher source ya funciona. Lo deja como warning y muestra el comando exacto del repo root solo cuando realmente quieres generar artefactos empaquetados con `npm run bootstrap`.

Alternativamente, crea `.env` manualmente:

```env
# Claude con clave de API
ANTHROPIC_API_KEY=sk-ant-...

# O Claude con token de suscripcion
# 1. claude auth login --claudeai
# 2. claude setup-token
ANTHROPIC_AUTH_MODE=claude-subscription
ANTHROPIC_AUTH_TOKEN=sk-ant-sid01-...

UNITY_PROJECT_PATH=/path/to/your/UnityProject  # Debe contener Assets/
JWT_SECRET=<generar con: openssl rand -hex 64>
```

### 3. Ejecutar

```bash
# Launcher inteligente: si hace falta abre setup, si no muestra el panel de entrada
strada

# Inicia directamente el canal por defecto en modo daemon
strada --daemon

# Comienza con canal web por defecto
strada start

# Modo CLI interactivo (la forma mas rapida de probar)
strada start --channel cli

# Modo daemon (operacion autonoma 24/7 con disparadores proactivos)
strada start --channel web --daemon

# Otros canales de chat
strada start --channel telegram
strada start --channel discord
strada start --channel slack
strada start --channel teams

# Supervisor siempre activo con reinicio automatico
strada supervise --channel web
```

```powershell
# Launcher fuente en Windows PowerShell
.\strada.ps1
.\strada.ps1 --daemon
.\strada.ps1 start
.\strada.ps1 start --channel cli
.\strada.ps1 start --channel web --daemon
```

### 4. Comandos CLI

```bash
./strada                  # Launcher canonico del source checkout
.\strada.ps1             # Launcher fuente para Windows PowerShell
strada.cmd               # Companion launcher para Windows Command Prompt
node strada.js            # Punto de entrada universal Node.js (funciona en cualquier SO sin wrappers de shell)
./strada install-command  # Instala un comando bare `strada` para el usuario
./strada uninstall        # Elimina el bare command instalado y los cambios gestionados en PATH/profile
.\strada.ps1 uninstall   # Lo mismo desde el checkout en Windows
strada uninstall --purge-config # Tambien borra el runtime state de Strada y los artefactos generados del checkout (pregunta primero en un checkout; --force omite la pregunta; los archivos rastreados por git siempre se conservan)
strada                    # Launcher inteligente despues de install-command
strada --daemon           # Inicia el canal por defecto en modo daemon
strada --web              # Abre el canal web o continua la configuracion web en una maquina nueva
strada --terminal         # Abre el canal de terminal o fuerza la configuracion en terminal en una maquina nueva
.\strada.ps1 setup --web # Abre el asistente web directamente desde PowerShell
.\strada.ps1 setup --terminal # Abre el asistente de terminal desde PowerShell
.\strada.ps1 doctor      # Ejecuta doctor desde PowerShell
./strada setup --web      # Abre directamente el asistente web
./strada setup --terminal # Usa directamente el asistente de terminal
./strada doctor           # Verifica instalacion/build/config
./strada start            # Inicia el agente
./strada supervise        # Ejecuta con supervisor de reinicio automatico
./strada update           # Comprueba e aplica actualizaciones
./strada update --check   # Comprueba actualizaciones sin aplicar
./strada version-info     # Muestra version, metodo de instalacion, estado de actualizacion
```

### 5. Habla con el

Una vez en ejecucion, envia un mensaje a traves de tu canal configurado:

```
> Analiza la estructura del proyecto
> Crea un nuevo modulo llamado "Combat" con un DamageSystem y un HealthComponent
> Encuentra todos los sistemas que consultan PositionComponent
> Ejecuta el build y corrige cualquier error
```

**Canal web:** Sin necesidad de terminal -- interactua a traves del dashboard web en `localhost:3000`.

### 6. Actualizacion Automatica

Strada.Brain comprueba automaticamente las actualizaciones diariamente y las aplica cuando esta inactivo. Los checkouts de codigo fuente y las instalaciones con `./strada install-command` se actualizan mediante git. Tras una actualizacion git satisfactoria, Strada tambien reescribe los wrappers del bare command instalado para que `strada` siga apuntando al checkout actual. Los comandos de actualizacion basados en npm solo aplican cuando exista una publicacion publica en npm.

| Variable | Por Defecto | Descripcion |
|----------|-------------|-------------|
| `AUTO_UPDATE_ENABLED` | `true` | Habilitar/deshabilitar actualizacion automatica |
| `AUTO_UPDATE_INTERVAL_HOURS` | `24` | Frecuencia de comprobacion (horas) |
| `AUTO_UPDATE_IDLE_TIMEOUT_MIN` | `5` | Minutos inactivo antes de aplicar actualizacion |
| `AUTO_UPDATE_BUILD_TIMEOUT_MIN` | `15` | Minutos que puede tardar cada paso de instalacion o compilacion de una actualizacion (y de su rollback) antes de revertirla |
| `AUTO_UPDATE_CHANNEL` | `latest` | npm dist-tag: `stable` o `latest` |
| `AUTO_UPDATE_NOTIFY` | `true` | Enviar notificaciones cuando se comprueban o instalan actualizaciones |
| `AUTO_UPDATE_AUTO_RESTART` | `true` | Reinicio automatico despues de actualizacion (requiere `strada daemon`) |

**Cuando una actualizacion falla o espera.** Si falla la instalacion, la compilacion o la comprobacion de salud, el checkout vuelve al commit anterior, salvo que durante la actualizacion se hayan modificado archivos versionados: entonces el rollback se rechaza para no descartar el trabajo de nadie, y el checkout conserva el commit fallido. En ambos casos el commit (o la version de npm) fallido queda retenido en `.strada/auto-update-hold.json` (en una instalacion npm, en un directorio propio de esa instalacion bajo la raiz de configuracion): el actualizador nunca lo reintenta por si mismo y, antes de probar algo mas nuevo, espera un plazo que se duplica con cada fallo consecutivo (un intervalo de comprobacion, luego el doble, el cuadruple, como maximo ocho veces). `strada status` muestra la retencion, `POST /api/update` responde `held_back`, `strada update` reintenta de inmediato y una actualizacion correcta la elimina. Tras una actualizacion, el daemon solo se reinicia cuando el chat esta inactivo y no hay tareas en curso; mientras espera lo registra cada 30 minutos, pide un reinicio manual a las dos horas y no inicia otra actualizacion hasta haberse reiniciado.

---

## Portal Web

El portal web integrado (`http://localhost:3000`) proporciona un espacio de trabajo de IA completo con 4 modos adaptativos al contexto:

| Modo | Atajo | Descripcion |
|------|-------|-------------|
| **Chat** | `Alt+1` | Interfaz conversacional con adjuntos de archivos, entrada de voz y renderizado de markdown |
| **Monitor** | `Alt+2` | Visualizacion DAG en tiempo real de descomposicion de objetivos, estados de tareas, pipeline de revision y controles de intervencion |
| **Canvas** | `Alt+3` | Espacio de trabajo visual con tldraw — 9 formas personalizadas (CodeBlock, UMLClass, APIEndpoint, DataFlow, etc.) generadas automaticamente desde la salida del agente |
| **Codigo** | `Alt+4` | Vista estilo IDE con editor Monaco (multi-pestana, resaltado de sintaxis), explorador de arbol de archivos y salida de terminal |

**Cambio automatico:** El portal cambia automaticamente de modo segun la actividad del agente — la ejecucion de objetivos abre Monitor, las escrituras de archivos abren Codigo, la salida visual abre Canvas. Los usuarios pueden anular con seleccion manual de modo; enviar un mensaje de chat restablece la anulacion.

**Atajos de teclado:** `Alt+1-4` cambio de modo, `Cmd/Ctrl+B` alternar barra lateral, `Cmd/Ctrl+\` alternar panel secundario, `Cmd/Ctrl+?` ayuda de atajos.

**Stack tecnologico:** React 19, Vite, Tailwind CSS v4, shadcn/ui, Zustand, TanStack Query, Radix UI, ReactFlow, tldraw, Monaco Editor.

### Interfaz moderna con Shadcn/UI + 21st.dev

El portal web presenta un diseno glassmorphism premium impulsado por shadcn/ui y componentes de la comunidad de [21st.dev](https://21st.dev) y [Magic UI](https://magicui.design):

- **Tema glassmorphism**: `backdrop-blur`, superficies translucidas, efectos de brillo y micro-interacciones en todos los paneles
- **Componentes Magic UI**: NumberTicker (metricas animadas), BlurFade (transiciones de pagina), BorderBeam (tarjetas activas), TypingAnimation (indicador "Pensando..."), SparklesText (destellos de marca), ShimmerButton (brillo de envio), CoolMode (easter egg de confeti)
- **Notificaciones Sonner**: Sistema de toasts con cierre automatico, colores de severidad, acciones de deshacer + hoja de Centro de Notificaciones persistente
- **Navegacion admin colapsable**: 11 paginas de administracion accesibles desde la barra lateral con auto-expansion consciente de la ruta
- **Primitivas compartidas**: PageSkeleton, PageError, CopyButton, Sparkline, StatusDot, Badge, Sheet, ScrollArea, Input, Table

---

## Ecosistema de Skills

Los skills son paquetes de funcionalidad opcionales que se pueden instalar, compartir y construir sobre Strada.Brain. Cada skill es un directorio con un manifiesto `SKILL.md` y configuracion de entorno opcional.

### Instalacion de skills

```bash
# Instalar desde cualquier repositorio git publico
strada skill install https://github.com/okandemirel/strada-skill-example

# Listar todos los skills instalados y su estado
strada skill list

# Actualizar todos los skills gestionados
strada skill update

# Buscar en el registro publico
strada skill search <consulta>

# Mostrar detalles de un skill instalado
strada skill info <nombre>

# Habilitar o deshabilitar un skill
strada skill enable <nombre>
strada skill disable <nombre>

# Eliminar un skill
strada skill remove <nombre>
```

### Crear un skill

Un skill es un directorio que contiene como minimo un archivo `SKILL.md` con frontmatter YAML:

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

### Carga en 3 niveles

Los skills se descubren desde tres ubicaciones, en orden de prioridad:

| Nivel | Ubicacion | Proposito |
|-------|-----------|-----------|
| **workspace** | `.strada/skills/` en la raiz de tu proyecto | Skills especificos del proyecto, maxima prioridad |
| **managed** | `~/.strada/skills/` | Skills instalados por el usuario via `strada skill install` |
| **bundled** | `src/skills/bundled/` dentro del checkout de Strada.Brain | Incluidos con la aplicacion, siempre disponibles |

Los skills de un nivel con mayor prioridad reemplazan a los del mismo nombre en niveles inferiores. Un skill cuyos requisitos no esten satisfechos pasa a estado `gated` y queda excluido de la superficie de herramientas activa hasta que se cumplan sus prerequisitos.

### Registro

El registro publico de skills es un indice JSON de skills mantenidos por la comunidad (11 skills y creciendo). Ejecuta `strada skill search` para explorarlos. Cada entrada lista el repositorio git, descripcion, etiquetas, version y autor. La URL del registro es configurable via `SKILL_REGISTRY_URL`.

### Skills Incluidos

| Skill | Descripcion | Requisitos |
|-------|-------------|------------|
| `hello-world` | Skill de prueba que repite mensajes | Ninguno |
| `github-utils` | Estado de PR, lista de issues, info de repo via CLI `gh` | Binario `gh` |
| `unity-helpers` | Buscar scripts, listar escenas, estructura del proyecto | Ninguno |
| `web-search` | Obtener URLs, busqueda con DuckDuckGo | Ninguno |
| `file-utils` | Conteo de palabras, lineas, buscar duplicados, tamano de directorio | Ninguno |
| `system-info` | Tiempo activo del SO, CPU/memoria/disco, interfaces de red | Ninguno |
| `json-utils` | Formatear, consultar (dot-path), comparar objetos JSON | Ninguno |

### Skills de la Comunidad

Instala desde el registro con un solo comando:

```bash
strada skill install notion
```

| Skill | Descripcion | Requisitos |
|-------|-------------|------------|
| `notion` | Buscar paginas, leer contenido, crear paginas | `NOTION_API_KEY` |
| `google-calendar` | Listar eventos, crear eventos, agenda del dia | `GOOGLE_CALENDAR_API_KEY` |
| `spotify` | Reproduciendo ahora, busqueda, control de reproduccion | `SPOTIFY_CLIENT_ID`, `SPOTIFY_CLIENT_SECRET` |
| `home-assistant` | Estados de entidades, activar/desactivar, llamar servicios | `HA_URL`, `HA_TOKEN` |

### Marketplace del Portal Web

El portal web incluye una pestana **Marketplace** en `/admin/skills` donde puedes explorar, buscar e instalar skills de la comunidad con un solo clic. Los skills instalados aparecen en la pestana **Installed** con controles para habilitar/deshabilitar.

---

## Codebase Memory Vault

El **Codebase Memory Vault** es memoria de codebase persistente y por proyecto que reemplaza la relectura de archivos en cada solicitud con busqueda hibrida (BM25 + vectorial) y simbolica (Personalized PageRank sobre el grafo de llamadas/imports). Entiende proyectos Unity y el propio codigo de Strada.Brain via **SelfVault**. Ahorros de tokens dramaticos en cada turno.

Introducido en **v4.2.69** (PR #11, 2026-04-14). Guia completa: [docs/vault.es.md](docs/vault.es.md).

**Fase 1 — Recuperacion hibrida:**
- SQLite por vault en `<proyecto>/.strada/vault/index.db` (better-sqlite3, WAL + FK)
- Tablas: `vault_files`, `vault_chunks`, `vault_chunks_fts` (FTS5/BM25), `vault_embeddings` (puntero HNSW), `vault_meta`
- BM25 + vectores fusionados via Reciprocal Rank Fusion (k = 60)
- Packing por presupuesto de tokens (`packByBudget`)
- Tres caminos de actualizacion: watcher chokidar (debounce 800 ms), write-hook (presupuesto 200 ms), `/vault sync` manual
- Short-circuit por hash xxhash64 — archivos sin cambios nunca se re-embeden
- Herramientas: `vault_init`, `vault_sync`, `vault_status`
- Portal `/admin/vaults`: pestanas Files y Search
- HTTP `/api/vaults/*`, evento WS `vault:update`

**Fase 2 — Grafo de simbolos, PPR, SelfVault, Graph UI:**
- Nuevas tablas `vault_symbols`, `vault_edges`, `vault_wikilinks`; `vault_meta.indexer_version = 'phase2.v1'`
- Extractores Tree-sitter WASM para TypeScript y C#; regex para wikilinks Markdown
- Formato de Symbol ID: `<lang>::<relPath>::<qualifiedName>` (externs: `<lang>::unresolved::<label>`)
- `.strada/vault/graph.canvas` (JSON Canvas 1.0), regenerado en cold start / `/vault sync` / drain del watcher
- **Personalized PageRank** re-rankea cuando `VaultQuery.focusFiles` esta presente
- **SelfVault** indexa `src/`, `web-portal/src/`, `tests/`, `docs/`, `AGENTS.md`, `CLAUDE.md` (omite symlinks)
- Endpoints nuevos: `GET /api/vaults/:id/canvas`, `GET /api/vaults/:id/symbols/by-name?q=X`, `GET /api/vaults/:id/symbols/:symbolId/callers`
- Portal gana pestana Graph via `@xyflow/react` + `@dagrejs/dagre`

**Configuracion (`config.vault`):**
- `enabled: false` por defecto — activa con `STRADA_VAULT_ENABLED=true`
- `writeHookBudgetMs: 200`, `debounceMs: 800`, `self.enabled: true`

**Inicio rapido:**

```bash
export STRADA_VAULT_ENABLED=true
npm start

# En el chat:
/vault init /ruta/a/tu/proyecto/unity
/vault sync
/vault status
```

**Endurecimiento de seguridad (commit `5563d48`):** escrituras atomicas del canvas, skip de symlinks, parser fresco por llamada, cap del body de request (DoS), GC de aristas huerfanas, damping PPR normalizado, cap 2 MB en extraccion de simbolos, invalidacion de cache de aristas, cota superior en `findCallers`.

**Hoja de ruta Fase 3:** resumenes rolling con Haiku, upgrade de FrameworkVault (busqueda semantica + extraccion de docstrings), acoplamiento bidireccional con el pipeline de Learning.

Consulta **[docs/vault.es.md](docs/vault.es.md)** para la referencia completa (arquitectura, pipeline de consulta, formas de la API HTTP, postura de seguridad, hoja de ruta Fase 3).

---

## Arquitectura

> **Agent Core v2 (en curso, detras de flags desactivados por defecto):** el `Orchestrator (PAOR Agent Loop)` reactivo que se muestra abajo esta siendo migrado a un plano de control unificado en `src/agent-core/control/` -- un unico `RunClock` / `Budget` / `FailureLedger` y un `CancelReason` tipado, que reemplazan los 5 timeouts dispersos + 3 contadores de fallos de v1 -- accesible a traves de una costura `AgentRunner` (`src/agent-core/runner/`). Es una reescritura tipo strangler-fig que preserva el endurecimiento ante incidentes de v1; **cada flag esta desactivado por defecto, por lo que el comportamiento actual es identico byte a byte al de v1.** Consulta [`src/agent-core/README.md`](src/agent-core/README.md) y [`plans/agent-core-v2/`](plans/agent-core-v2/).

```
+-----------------------------------------------------------------+
|  Canales de Chat + Portal Web (4 modos, shadcn/ui + Magic UI)    |
|  Web | Telegram | Discord | Slack | CLI | Teams                 |
+------------------------------+----------------------------------+
                               |
                    Interfaz IChannelAdapter
                               |
+------------------------------v----------------------------------+
|  Orquestador (Bucle de Agente PAOR)                              |
|  Planificar -> Actuar -> Observar -> Reflexionar maquina estados |
|  Recuperacion de instintos, clasificacion de fallos, replan. aut.|
+-------+--------------+-------------+-----------+----------------+
        |              |             |           |
+-------v------+ +-----v------+ +---v--------+ +v-----------------+
| Proveedores  | | 40+ Herram.| | Contexto   | | Sistema de       |
| de IA        | | E/S Archiv.| | AgentDB    | |  Aprendizaje     |
| Claude (pri.)| | Ops. Git   | | (SQLite +  | | TypedEventBus    |
| OpenAI, Kimi | | Ejec. Shell| |  HNSW)     | | Hybrid ponderado |
| DeepSeek,Qwen| | .NET Build | | Vectores   | | Ciclo de vida    |
| MiniMax, Groq| | Strada Gen | | RAG        | |  de instintos    |
| Ollama + mas | |            | | Identidad  | | Cadenas herram.  |
+--------------+ +------+-----+ +---+--------+ +--+---------------+
                        |           |              |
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

### Como funciona el bucle del agente

1. **Mensaje recibido** desde un canal de chat (texto, imagenes, video, audio o documentos)
2. **Recuperacion de memoria** -- busqueda hibrida de AgentDB (70% semantica HNSW + 30% TF-IDF) encuentra las conversaciones pasadas mas relevantes
3. **Recuperacion RAG** -- busqueda semantica sobre tu codigo C# (vectores HNSW, top 6 resultados)
4. **Recuperacion de instintos** -- consulta proactivamente patrones aprendidos relevantes para la tarea (coincidencia semantica + palabras clave)
5. **Contexto de identidad** -- inyecta la identidad persistente del agente (UUID, conteo de arranques, tiempo activo, estado de recuperacion de fallos)
6. **Capa de auto-mejora en tiempo de ejecucion** -- los artefactos activos de runtime (`skill`, `workflow`, `knowledge_patch`) inyectan orientacion interna; los artefactos en shadow se mantienen solo en evaluacion
7. **Capa de replay de ejecucion** -- las ramas de exito/fallo previas del mismo entorno se inyectan antes de reintentar planificaciones
8. **Fase PLAN** -- el LLM crea un plan numerado, informado por conocimientos aprendidos y fallos pasados
9. **Fase ACTUAR** -- el LLM ejecuta llamadas a herramientas siguiendo el plan
10. **OBSERVAR** -- se registran resultados; recuperacion de errores analiza fallos; el clasificador de fallos categoriza errores
11. **REFLEXIONAR** -- cada 3 pasos (o en error), el LLM decide: **CONTINUAR**, **REPLANIFICAR** o **HECHO**
12. **Replanificacion automatica** -- si ocurren 3+ fallos consecutivos del mismo tipo, fuerza un nuevo enfoque evitando estrategias fallidas
13. **Repetir** hasta 50 iteraciones hasta completar
14. **Aprendizaje** -- los resultados de herramientas fluyen a traves del TypedEventBus al pipeline de aprendizaje para almacenamiento inmediato de patrones
15. **Respuesta enviada** al usuario a traves del canal (streaming si es compatible)

---

## Sistema de Memoria

El backend de memoria activo es `AgentDBMemory` -- SQLite con indexacion vectorial HNSW y una arquitectura de auto-clasificacion en tres niveles.

**Memoria de tres niveles:**
- **Memoria de trabajo** -- contexto de sesion activa, promovida automaticamente tras uso sostenido
- **Memoria efimera** -- almacenamiento a corto plazo, desalojada automaticamente al alcanzar umbrales de capacidad
- **Memoria persistente** -- almacenamiento a largo plazo, promovida desde la efimera segun frecuencia de acceso e importancia

**Como funciona:**
- El historial de sesion se recorta con umbrales por proveedor, y los fragmentos recortados se persisten en memoria antes de salir de la ventana de contexto activa
- La recuperacion hibrida combina 70% de similitud semantica (vectores HNSW) con 30% de coincidencia de palabras clave TF-IDF
- La herramienta `strada_analyze_project` almacena en cache el analisis de estructura del proyecto para inyeccion instantanea de contexto
- La memoria persiste entre reinicios en el directorio `MEMORY_DB_PATH` (por defecto: `.strada-memory/`)
- El resumidor de sesion actualiza la memoria de ejecucion de tareas cada 10 mensajes activos y de nuevo durante la limpieza de sesion
- La migracion automatica desde el legado FileMemoryManager se ejecuta en el primer inicio

**Respaldo:** Si la inicializacion de AgentDB falla, el sistema recurre automaticamente a `FileMemoryManager` (JSON + TF-IDF).

---

## Sistema de Aprendizaje

El sistema de aprendizaje observa el comportamiento del agente y aprende de los errores a traves de un pipeline orientado a eventos.

**Pipeline orientado a eventos:**
- Los resultados de herramientas fluyen a traves del `TypedEventBus` hacia un `LearningQueue` serial para procesamiento inmediato
- Sin procesamiento por lotes basado en temporizadores -- los patrones se detectan y almacenan a medida que ocurren
- El `LearningQueue` usa FIFO acotado con aislamiento de errores (los fallos de aprendizaje nunca provocan un fallo del agente)

**Puntuacion de confianza hibrida ponderada:**
- Confianza = suma ponderada de 5 factores: tasaExito (0.35), fuerza del patron (0.25), recencia (0.20), coincidencia de contexto (0.15), verificacion (0.05)
- Las puntuaciones de veredicto (0.0-1.0) actualizan contadores de evidencia alfa/beta para intervalos de confianza
- Los parametros alfa/beta se mantienen para estimacion de incertidumbre pero no se usan para el calculo principal de confianza

**Ciclo de vida de instintos:**
- **Propuesto** (nuevo) -- por debajo de 0.7 de confianza
- **Activo** -- entre 0.7 y 0.9 de confianza
- **Evolucionado** -- por encima de 0.9, propuesto para promocion a permanente
- **Obsoleto** -- por debajo de 0.3, marcado para eliminacion
- **Periodo de enfriamiento** -- ventana de 7 dias con requisitos minimos de observacion antes de cambios de estado
- **Permanente** -- congelado, sin mas actualizaciones de confianza

**Recuperacion activa:** Los instintos se consultan proactivamente al inicio de cada tarea usando el `InstinctRetriever`. Busca por similitud de palabras clave y embeddings vectoriales HNSW para encontrar patrones aprendidos relevantes, que se inyectan en el prompt de la fase PLAN.

**Aprendizaje entre sesiones:** Los instintos llevan metadatos de procedencia (sesion de origen, conteo de sesiones) para transferencia de conocimiento entre sesiones.

---

## Descomposicion de Objetivos

Las solicitudes complejas de multiples pasos se descomponen automaticamente en un grafo aciclico dirigido (DAG) de sub-objetivos.

**GoalDecomposer:**
- La verificacion previa heuristica evita llamadas al LLM para tareas simples (coincidencia de patrones para indicadores de complejidad)
- El LLM genera estructuras DAG con aristas de dependencia y profundidad recursiva opcional (hasta 3 niveles)
- El algoritmo de Kahn valida la estructura DAG libre de ciclos
- Re-descomposicion reactiva: cuando un nodo falla, puede dividirse en pasos de recuperacion mas pequenos

**Ejecucion de Objetivos (via SupervisorDispatcher):**
- Ejecucion paralela por olas que respeta el orden de dependencias
- Limitacion de concurrencia basada en semaforo (`SUPERVISOR_MAX_PARALLEL_NODES`)
- Presupuestos de fallo (`SUPERVISOR_MAX_FAILURE_BUDGET`) con umbrales configurables
- Timeout por nodo con propagacion de AbortSignal a la capa fetch
- Fallback de proveedor con reconocimiento de salud via ProviderHealthRegistry
- Estado persistente del arbol de objetivos via `GoalStorage` (SQLite) para reanudacion tras reinicio

---

## Sintesis de Cadenas de Herramientas

El agente detecta y sintetiza automaticamente patrones de cadenas de herramientas multiples en herramientas compuestas reutilizables. V2 agrega ejecucion paralela basada en DAG y saga rollback para cadenas complejas.

**Pipeline:**
1. **ChainDetector** -- analiza datos de trayectorias para encontrar secuencias recurrentes de herramientas (ej., `file_read` -> `file_edit` -> `dotnet_build`)
2. **ChainSynthesizer** -- usa el LLM para generar un `CompositeTool` con mapeo adecuado de entradas/salidas y descripcion
3. **ChainValidator** -- validacion post-sintesis con retroalimentacion en tiempo de ejecucion; rastrea el exito de ejecucion de cadenas via puntuacion de confianza ponderada
4. **ChainManager** -- orquestador de ciclo de vida: carga cadenas existentes al inicio, ejecuta deteccion periodica, invalida automaticamente cadenas cuando se eliminan herramientas componentes

**Mejoras V2:**
- **Ejecucion DAG** -- los pasos independientes se ejecutan en paralelo
- **Saga rollback** -- al fallar un paso, los pasos anteriores se deshacen en orden inverso
- **Versionado de cadenas** -- las versiones antiguas se archivan

**Seguridad:** Las herramientas compuestas heredan los indicadores de seguridad mas restrictivos de sus herramientas componentes.

**Cascada de confianza:** Los instintos de cadena siguen el mismo ciclo de vida de confianza que los instintos regulares. Las cadenas que caen por debajo del umbral de obsolescencia se desregistran automaticamente.

---

## Orquestacion Multi-Agente

Multiples instancias de agente pueden ejecutarse simultaneamente con aislamiento de sesion por canal.

**AgentManager:**
- Crea y gestiona instancias de agente por canal/sesion
- El aislamiento de sesion asegura que los agentes en diferentes canales no interfieran entre si
- Configurable via `MULTI_AGENT_ENABLED` (habilitado por defecto; usa `false` para volver al comportamiento legacy de agente unico)

**AgentBudgetTracker:**
- Seguimiento de tokens y costos por agente con limites de presupuesto configurables
- Topes de presupuesto diario/mensual compartidos entre todos los agentes
- El agotamiento del presupuesto activa degradacion controlada (modo solo lectura) en lugar de un fallo abrupto

**AgentRegistry:**
- Registro central de todas las instancias de agente activas
- Soporta verificaciones de salud y apagado controlado
- Cuando esta deshabilitado, el sistema opera de forma identica al camino legacy de agente unico

---

## Delegacion de Tareas

Los agentes pueden delegar sub-tareas a otros agentes usando un sistema de enrutamiento por niveles.

**TierRouter (4 niveles):**
- **Nivel 1** -- tareas simples manejadas por el agente actual (sin delegacion)
- **Nivel 2** -- complejidad moderada, delegada a un agente secundario
- **Nivel 3** -- alta complejidad, delegada con presupuesto extendido
- **Nivel 4** -- tareas criticas que requieren capacidades de agente especializadas

**DelegationManager:**
- Gestiona el ciclo de vida de la delegacion: crear, rastrear, completar, cancelar
- Impone profundidad maxima de delegacion (por defecto: 2) para prevenir bucles infinitos de delegacion
- Consciente del presupuesto: las tareas delegadas heredan una porcion del presupuesto restante del padre

**DelegationTool:**
- Expuesta como una herramienta que el agente puede invocar para delegar trabajo
- Incluye agregacion de resultados de sub-tareas delegadas

El setup nuevo escribe `TASK_DELEGATION_ENABLED=true` por defecto, pero la delegacion solo se inicializa cuando `MULTI_AGENT_ENABLED=true`.

---

## Decaimiento y Consolidacion de Memoria

Las entradas de memoria decaen naturalmente con el tiempo usando un modelo de decaimiento exponencial, mientras la consolidacion en inactividad reduce la redundancia.

**Decaimiento exponencial:**
- Cada entrada de memoria tiene una puntuacion de decaimiento que disminuye con el tiempo
- La frecuencia de acceso y la importancia aumentan la resistencia al decaimiento
- Los instintos estan exentos del decaimiento (nunca expiran)

**Consolidacion en inactividad:**
- Durante periodos de baja actividad, el motor de consolidacion identifica memorias semanticamente similares usando clustering HNSW
- Las memorias relacionadas se fusionan en resumenes consolidados, reduciendo el almacenamiento y mejorando la calidad de recuperacion
- Eliminacion suave con capacidad de deshacer: las memorias fuente consolidadas se marcan como consolidadas (no se eliminan fisicamente) y pueden restaurarse

**Motor de consolidacion:**
- Umbral de similitud configurable para deteccion de clusters
- Procesamiento por lotes con tamanos de fragmento configurables
- Registro completo de auditoria de operaciones de consolidacion

---

## Subsistema de Despliegue

Un sistema de despliegue opcional con puertas de aprobacion humana y proteccion de disyuntor.

**ReadinessChecker:**
- Valida la disponibilidad del sistema antes del despliegue (estado de compilacion, resultados de pruebas, disponibilidad de recursos)
- Criterios de disponibilidad configurables

**DeployTrigger:**
- Se integra con el sistema de disparadores del daemon como un nuevo tipo de disparador
- Se activa cuando se cumplen las condiciones de despliegue (ej., todas las pruebas pasan, aprobacion concedida)
- Incluye una cola de aprobacion: los despliegues requieren aprobacion humana explicita antes de la ejecucion

**DeploymentExecutor:**
- Ejecuta pasos de despliegue en secuencia con capacidad de rollback
- La sanitizacion de variables de entorno previene la filtracion de credenciales en los registros de despliegue
- Disyuntor: los fallos consecutivos de despliegue activan un enfriamiento automatico para prevenir fallos en cascada

**Seguridad:** El despliegue esta deshabilitado por defecto y requiere habilitacion explicita via configuracion. Todas las acciones de despliegue se registran y son auditables.

---

### Agent Core (Bucle OODA Autonomo)

Cuando el modo daemon esta activo, el Agent Core ejecuta un bucle continuo de observar-orientar-decidir-actuar:

- **Observar**: Recopila el estado del entorno desde el conjunto de observadores registrados. El cableado daemon por defecto usa hoy observadores de trigger, user-activity y git-state; build/test solo se conectan cuando esas senales de runtime estan disponibles
- **Orientar**: Puntua las observaciones usando prioridad informada por aprendizaje (PriorityScorer con integracion de instintos)
- **Decidir**: Razonamiento LLM con limitacion consciente del presupuesto (intervalo minimo de 30s, umbral de prioridad, piso de presupuesto)
- **Actuar**: Envia objetivos, notifica al usuario o espera (el agente puede decidir "nada que hacer")

Seguridad: proteccion tickInFlight, limitacion de tasa, piso de presupuesto (10%) y aplicacion de DaemonSecurityPolicy.
Limite de autoridad: Agent Core es un generador proactivo de objetivos y notificaciones, no un reemplazo paralelo del ejecutor PAOR. La ejecucion interactiva y en background sigue pasando por el bucle PAOR del orchestrator, la pipeline de verificacion y los controles compartidos de loop-recovery.

### Enrutamiento Inteligente Multi-Proveedor

Con 2+ proveedores configurados, Strada.Brain enruta automaticamente las tareas al proveedor optimo:

| Tipo de Tarea | Estrategia de Enrutamiento |
|---------------|---------------------------|
| Planificacion | Ventana de contexto mas amplia (Claude > GPT > Gemini) |
| Generacion de Codigo | Fuerte invocacion de herramientas (Claude > Kimi > OpenAI) |
| Revision de Codigo | Modelo diferente al executor (sesgo de diversidad) |
| Preguntas Simples | Mas rapido/economico (Groq > Kimi > Ollama) |
| Depuracion | Fuerte analisis de errores |

**Presets**: `budget` (optimizado en costos), `balanced` (por defecto), `performance` (calidad primero)
**Cambio de Fase PAOR**: Diferentes proveedores para las fases de planificacion vs ejecucion vs reflexion.
**Consenso**: Confianza baja → segunda opinion automatica de un proveedor diferente.

### Integracion con Strada.MCP

Strada.Brain detecta [Strada.MCP](https://github.com/okandemirel/Strada.MCP) (servidor MCP de Unity) e informa al agente sobre las capacidades MCP disponibles, incluyendo control de tiempo de ejecucion, operaciones de archivos, git, compilacion .NET, analisis de codigo y gestion de escenas/prefabs. Solo las herramientas MCP de accion ejecutables en el runtime actual de Brain entran en la superficie de herramientas del worker; las capacidades MCP limitadas por bridge/runtime siguen contando como authoritative docs/resources.

---

## Modo Daemon

El daemon proporciona operacion autonoma 24/7 con un sistema de disparadores impulsado por latidos. Cuando el modo daemon esta activo, el **bucle OODA del Agent Core** se ejecuta dentro de los ticks del daemon, observando el entorno y actuando proactivamente entre las interacciones del usuario. El comando `/autonomous on` ahora se propaga a la DaemonSecurityPolicy, habilitando la operacion completamente autonoma sin solicitudes de aprobacion por accion.

```bash
npm run dev -- daemon --channel web
```

**HeartbeatLoop:**
- Intervalo de tick configurable que evalua los disparadores registrados en cada ciclo
- Evaluacion secuencial de disparadores que previene condiciones de carrera en el presupuesto
- Persiste el estado de ejecucion para recuperacion ante fallos

**Tipos de disparadores:**
- **Cron** -- tareas programadas usando expresiones cron
- **Vigilancia de archivos** -- monitorea cambios en el sistema de archivos en rutas configuradas
- **Checklist** -- se dispara cuando los items del checklist vencen
- **Webhook** -- endpoint HTTP POST que activa tareas ante solicitudes entrantes
- **Deploy** -- se activa cuando se cumplen las condiciones de despliegue (requiere puerta de aprobacion)

**Resiliencia:**
- **Circuit breakers** -- por disparador con enfriamiento por backoff exponencial, persistidos entre reinicios
- **Seguimiento de presupuesto** -- tope diario de gasto en USD con eventos de alerta de umbral
- **Deduplicacion de disparadores** -- supresion basada en contenido y en enfriamiento para prevenir disparos duplicados
- **Supresion de solapamiento** -- omite disparadores que ya tienen una tarea activa en ejecucion

**Seguridad:**
- `DaemonSecurityPolicy` controla que herramientas requieren aprobacion del usuario cuando son invocadas por disparadores del daemon
- `ApprovalQueue` con expiracion configurable para operaciones de escritura

**Reportes:**
- `NotificationRouter` enruta eventos a canales configurados segun nivel de urgencia (silencioso/bajo/medio/alto/critico)
- Limitacion de tasa por urgencia y soporte de horas de silencio (notificaciones no criticas se almacenan en buffer)
- `DigestReporter` genera reportes de resumen periodicos
- Todas las notificaciones se registran en el historial SQLite

---

## Sistema de Identidad

El agente mantiene una identidad persistente entre sesiones y reinicios.

**IdentityStateManager** (respaldado por SQLite):
- UUID unico del agente generado en el primer arranque
- Conteo de arranques, tiempo activo acumulado, marcas de tiempo de ultima actividad
- Contadores totales de mensajes y tareas
- Deteccion de apagado limpio para recuperacion ante fallos
- Cache de contadores en memoria con volcado periodico para minimizar escrituras en SQLite

**Preferencias de usuario y continuidad web:**
- Las preferencias en lenguaje natural como el nombre del asistente, formato de respuesta y modo ultrathink se persisten en el almacen de perfil de usuario
- El canal web mantiene un perfil estable en el navegador via `profileId` + `profileToken`, mientras que las reconexiones usan un `reconnectToken` rotativo
- Actualizar `localhost` mantiene al mismo usuario web logico mientras el almacenamiento del navegador permanezca intacto y el usuario no haya reiniciado la sesion explicitamente

**Recuperacion ante fallos:**
- Al iniciar, si la sesion anterior no se cerro limpiamente, construye un `CrashRecoveryContext`
- Incluye duracion de la inactividad, arboles de objetivos interrumpidos y conteo de arranques
- Se inyecta en el prompt del sistema para que el LLM reconozca naturalmente el fallo y pueda reanudar el trabajo interrumpido

---

## Referencia de Configuracion

Toda la configuracion se realiza mediante variables de entorno. Consulta `.env.example` para la lista completa.

### Requeridas

| Variable | Descripcion |
|----------|-------------|
| Acceso a proveedor IA | Al menos una credencial de proveedor, `ANTHROPIC_AUTH_MODE=claude-subscription` + `ANTHROPIC_AUTH_TOKEN`, `OPENAI_AUTH_MODE=chatgpt-subscription` o una `PROVIDER_CHAIN` con `ollama` |
| `UNITY_PROJECT_PATH` | Ruta absoluta al directorio raiz de tu proyecto Unity (debe contener `Assets/`) |
| `JWT_SECRET` | Secreto para firma JWT. Generar: `openssl rand -hex 64` |

### Proveedores de IA

Cualquier proveedor soportado funciona. Todos los proveedores listados a continuacion estan implementados; la mayoria se activa con una clave de API, y para las conversaciones tambien se admiten tokens de suscripcion de Claude y la suscripcion local de ChatGPT/Codex.

| Variable | Proveedor | Modelo por Defecto |
|----------|-----------|-------------------|
| `ANTHROPIC_API_KEY` | Clave de API de Claude | `claude-sonnet-4-20250514` |
| `ANTHROPIC_AUTH_MODE` | Modo de autenticacion de Claude | `api-key` (por defecto) o `claude-subscription` |
| `ANTHROPIC_AUTH_TOKEN` | Token bearer de suscripcion Claude | generado con `claude setup-token` cuando `ANTHROPIC_AUTH_MODE=claude-subscription` |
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
| `OLLAMA_BASE_URL` | Ollama (local) | `llama3` |
| `PROVIDER_CHAIN` | Orden de failover | ej. `claude,kimi,deepseek,ollama` |
| `OPENAI_AUTH_MODE` | Modo de autenticacion de OpenAI | `api-key` (por defecto) o `chatgpt-subscription` |
| `OPENAI_CHATGPT_AUTH_FILE` | Archivo opcional de sesion Codex | por defecto `~/.codex/auth.json` cuando `OPENAI_AUTH_MODE=chatgpt-subscription` |

**Cadena de proveedores:** Configura `PROVIDER_CHAIN` con una lista de nombres de proveedores separados por comas. Strada sigue siendo el plano de control y usa esta cadena como pool de orquestacion por defecto para el worker principal, el routing del supervisor y sus fallbacks. Ejemplo: `PROVIDER_CHAIN=kimi,deepseek,claude` usa Kimi primero, DeepSeek si Kimi falla, luego Claude.
`claude` puede funcionar con `ANTHROPIC_API_KEY` o con `ANTHROPIC_AUTH_MODE=claude-subscription` usando `ANTHROPIC_AUTH_TOKEN`; `openai` puede funcionar con `OPENAI_API_KEY` o con la sesion local de suscripcion ChatGPT/Codex.
La aclaracion tambien forma parte de ese plano de control. Un worker puede proponer una pregunta al usuario, pero Strada ahora ejecuta primero una fase interna de `clarification-review` antes de convertir cualquier borrador en un turno `ask_user`.
La finalizacion tambien pasa ahora por un verifier pipeline interno. La verificacion de build, la comprobacion targeted repro / failing-path, la revision de logs, la conformance de Strada y la completion review deben quedar limpias antes de que Strada termine. `/routing info` y el dashboard ahora muestran tanto las trazas de ejecucion reales como los phase outcomes (`approved`, `continued`, `replanned`, `blocked`).
Strada ahora tambien mantiene un execution journal y rollback memory internos por tarea. Los replans pueden reutilizar el ultimo checkpoint estable, recordar ramas agotadas, llevar un project/world anchor y devolver adaptive phase scores al routing sin lore hardcodeado por proveedor. Esos scores ahora tambien consideran verifier clean rate, rollback pressure, retry count, repeated failure fingerprints, repeated world-context failures, phase-local token cost, provider catalog freshness y official alignment / capability drift del catalogo compartido.
La memoria ahora tambien se separa por rol: user profile state guarda nombre/preferencias/autonomy, task execution memory guarda session summaries/open items/rollback state, y project/world memory ahora se inyecta explicitamente desde el project root activo y la AgentDB analysis cacheada. Task execution memory solo mantiene el `latest snapshot` de la identidad activa; la `persisted chronology` de un task run exacto no vive ahi. Esa misma capa project/world ahora tambien alimenta recovery memory y adaptive routing, mientras semantic retrieval sigue agregando memoria relevante en vivo por separado.
El `execution replay` cross-session ahora usa esa misma ruta: Strada guarda project/world-aware recovery summaries dentro de learning trajectories e inyecta los success/failure branches previos mas relevantes como capa de contexto `Execution Replay` antes de repetir trabajo similar.
La correlacion del replay ahora tambien se persiste con `taskRunId` scoped al chat, para que tareas concurrentes dentro del mismo chat no mezclen phase telemetry ni recovery history. La `persisted chronology` de un task run exacto vive en esas learning trajectories / replay contexts indexadas por `taskRunId`.
Ese mismo camino de learning ahora tambien materializa runtime self-improvement artifacts: los patrones repetidos con alta confianza nacen primero como `skill`, `workflow` o `knowledge_patch` en estado `shadow`; solo las evaluaciones shadow limpias respaldadas por verifier los promocionan a guidance `active`. `/routing info` y el dashboard muestran telemetria identity-scoped para el proyecto actual: estado, muestras y reparto clean/retry/failure.
Ese replay context ahora tambien persiste phase/provider telemetry, para que el adaptive routing pueda reutilizar workers exitosos en tareas similares en lugar de depender solo de la runtime history en memoria.

**Importante:** `OPENAI_AUTH_MODE=chatgpt-subscription` solo cubre los turnos de conversacion de OpenAI dentro de Strada. No concede cuota de API ni de embeddings de OpenAI. Si eliges `EMBEDDING_PROVIDER=openai`, sigues necesitando `OPENAI_API_KEY`.
`ANTHROPIC_AUTH_MODE=claude-subscription` usa un token bearer generado desde un login local de Claude (`claude auth login --claudeai` y luego `claude setup-token`). Anthropic documenta la autenticacion de suscripcion de claude.ai como limitada a Claude Code y Claude.ai, asi que este modo se ofrece como una opcion avanzada bajo responsabilidad del usuario.
Strada no le devuelve al usuario los siguientes pasos obvios. Si un proveedor devuelve un analisis incompleto, pregunta que debe hacer despues o hace una afirmacion amplia de finalizacion sin evidencia suficiente, Strada reabre el bucle, ejecuta otra pasada de inspeccion/revision y solo responde cuando el resultado esta verificado o queda un bloqueo externo real.

### Canales de Chat

**Web:**
| Variable | Descripcion |
|----------|-------------|
| `WEB_CHANNEL_PORT` | Puerto para el dashboard web (por defecto: `3000`) |

**Telegram:**
| Variable | Descripcion |
|----------|-------------|
| `TELEGRAM_BOT_TOKEN` | Token de @BotFather |
| `ALLOWED_TELEGRAM_USER_IDS` | IDs de usuario de Telegram separados por comas (requerido, bloquea todo si esta vacio) |

**Discord:**
| Variable | Descripcion |
|----------|-------------|
| `DISCORD_BOT_TOKEN` | Token del bot de Discord |
| `DISCORD_GUILD_ID` | ID del servidor (guild) de Discord |
| `ALLOWED_DISCORD_USER_IDS` | IDs de usuario separados por comas (bloquea todo si esta vacio) |
| `ALLOWED_DISCORD_ROLE_IDS` | IDs de roles separados por comas para acceso basado en roles |

**Slack:**
| Variable | Descripcion |
|----------|-------------|
| `SLACK_BOT_TOKEN` | `xoxb-...` Token del bot |
| `SLACK_APP_TOKEN` | `xapp-...` Token a nivel de aplicacion (para modo socket) |
| `SLACK_SIGNING_SECRET` | Secreto de firma de la app de Slack |
| `ALLOWED_SLACK_USER_IDS` | IDs de usuario separados por comas (**abierto a todos si esta vacio**) |
| `ALLOWED_SLACK_WORKSPACES` | IDs de workspace separados por comas (**abierto a todos si esta vacio**) |

**Teams:**
| Variable | Descripcion |
|----------|-------------|
| `TEAMS_APP_ID` | ID de la app de Microsoft Teams |
| `TEAMS_APP_PASSWORD` | Contrasena de la app de Microsoft Teams |
| `TEAMS_ALLOWED_USER_IDS` | IDs de usuario de Teams separados por comas con permiso para enviar mensajes al bot |
| `TEAMS_ALLOW_OPEN_ACCESS` | Poner `true` para permitir trafico Teams entrante sin lista de usuarios |

### Funcionalidades

| Variable | Por Defecto | Descripcion |
|----------|-------------|-------------|
| `RAG_ENABLED` | `true` | Habilitar busqueda semantica de codigo sobre tu proyecto C# |
| `EMBEDDING_PROVIDER` | `auto` | Proveedor de embeddings: `auto`, `openai`, `gemini`, `mistral`, `together`, `fireworks`, `qwen`, `ollama` |
| `EMBEDDING_DIMENSIONS` | (proveedor por defecto) | Dimensiones del vector de salida (Matryoshka: 128-3072 para Gemini/OpenAI) |
| `MEMORY_ENABLED` | `true` | Habilitar memoria persistente de conversaciones |
| `MEMORY_DB_PATH` | `.strada-memory` | Directorio para archivos de base de datos de memoria |
| `WEB_CHANNEL_PORT` | `3000` | Puerto del dashboard web |
| `DASHBOARD_ENABLED` | `false` | Habilitar dashboard HTTP de monitoreo |
| `DASHBOARD_PORT` | `3100` | Puerto del servidor del dashboard |
| `ENABLE_WEBSOCKET_DASHBOARD` | `false` | Habilitar dashboard en tiempo real via WebSocket |
| `WEBSOCKET_DASHBOARD_AUTH_TOKEN` | (no definido) | Token bearer opcional para autenticacion del dashboard WebSocket; cuando esta presente tambien protege las APIs del dashboard; cuando esta ausente, el dashboard integrado same-origin arranca un token de alcance de proceso automaticamente |
| `WEBSOCKET_DASHBOARD_ALLOWED_ORIGINS` | (no definido) | Origenes adicionales permitidos para el dashboard WebSocket (separados por comas) |
| `LLM_STREAM_INITIAL_TIMEOUT_MS` | `600000` | Tiempo maximo para esperar que una respuesta en streaming comience antes de considerarla paralizada |
| `LLM_STREAM_STALL_TIMEOUT_MS` | `120000` | Intervalo maximo entre fragmentos de streaming antes de considerar la respuesta paralizada |
| `ENABLE_PROMETHEUS` | `false` | Habilitar endpoint de metricas Prometheus (puerto 9090) |
| `MULTI_AGENT_ENABLED` | `true` | Habilitar orquestacion multi-agente; usa `false` para el modo legacy de agente unico |
| `TASK_MAX_CONCURRENT` | `3` | Numero maximo de tareas en segundo plano que pueden ejecutarse simultaneamente entre conversaciones distintas |
| `TASK_MESSAGE_BURST_WINDOW_MS` | `350` | Ventana de tiempo para fusionar mensajes consecutivos rapidos del usuario en una tarea ordenada |
| `TASK_MESSAGE_BURST_MAX_MESSAGES` | `8` | Maximo de mensajes consecutivos a fusionar en un solo burst de tarea |
| `TASK_DELEGATION_ENABLED` | `true` | Habilitar delegacion de tareas entre agentes; la delegacion solo se inicializa cuando `MULTI_AGENT_ENABLED=true` |
| `AGENT_MAX_DELEGATION_DEPTH` | `2` | Profundidad maxima de cadena de delegacion |
| `AGENT_MAX_CONCURRENT_DELEGATIONS` | `3` | Maximo de delegaciones concurrentes por agente padre |
| `DELEGATION_VERBOSITY` | `normal` | Verbosidad del registro de delegacion: `quiet`, `normal` o `verbose` |
| `DEPLOY_ENABLED` | `false` | Habilitar subsistema de despliegue |
| `SOUL_FILE` | `soul.md` | Ruta al archivo de personalidad del agente (recarga en caliente al cambiar) |
| `SOUL_FILE_WEB` | (no definido) | Anulacion de personalidad por canal para el canal web |
| `SOUL_FILE_TELEGRAM` | (no definido) | Anulacion de personalidad por canal para Telegram |
| `SOUL_FILE_DISCORD` | (no definido) | Anulacion de personalidad por canal para Discord |
| `SOUL_FILE_SLACK` | (no definido) | Anulacion de personalidad por canal para Slack |
| `READ_ONLY_MODE` | `false` | Bloquear todas las operaciones de escritura |
| `LOG_LEVEL` | `info` | `error`, `warn`, `info` o `debug` |

### Enrutamiento y Consenso

| Variable | Por Defecto | Descripcion |
|----------|-------------|-------------|
| `ROUTING_PRESET` | `balanced` | Preset de enrutamiento: `budget`, `balanced` o `performance` |
| `ROUTING_PHASE_SWITCHING` | `true` | Habilitar cambio de fases PAOR entre proveedores |
| `CONSENSUS_MODE` | `auto` | Modo de consenso: `auto`, `critical-only`, `always` o `disabled` |
| `CONSENSUS_THRESHOLD` | `0.5` | Umbral de confianza para activar consenso |
| `CONSENSUS_MAX_PROVIDERS` | `3` | Maximo de proveedores a consultar para consenso |
| `MODEL_INTELLIGENCE_ENABLED` | `true` | Habilitar actualizacion del catalogo compartido en vivo de modelos/proveedores |
| `MODEL_INTELLIGENCE_REFRESH_HOURS` | `24` | Cadencia de actualizacion de metadatos de modelos y snapshots oficiales del proveedor |
| `MODEL_INTELLIGENCE_PROVIDER_SOURCES_PATH` | `src/agents/providers/provider-sources.json` | Registro JSON de URLs oficiales de docs/noticias de proveedores que alimentan las capacidades dinamicas del proveedor y el selector de modelos |
| `STRADA_DAEMON_DAILY_BUDGET` | `1.0` | Presupuesto diario (USD) para modo daemon |

### Limitacion de Tasa

| Variable | Por Defecto | Descripcion |
|----------|-------------|-------------|
| `RATE_LIMIT_ENABLED` | `false` | Habilitar limitacion de tasa |
| `RATE_LIMIT_MESSAGES_PER_MINUTE` | `0` | Limite de mensajes por usuario por minuto (0 = ilimitado) |
| `RATE_LIMIT_MESSAGES_PER_HOUR` | `0` | Limite por hora por usuario |
| `RATE_LIMIT_TOKENS_PER_DAY` | `500000` | Cuota diaria global de tokens (0 = ilimitado) |
| `RATE_LIMIT_DAILY_BUDGET_USD` | `5` | Tope de gasto diario en USD (0 = ilimitado) |
| `RATE_LIMIT_MONTHLY_BUDGET_USD` | `100` | Tope de gasto mensual en USD (0 = ilimitado) |

### Seguridad

| Variable | Por Defecto | Descripcion |
|----------|-------------|-------------|
| `JWT_SECRET` | (no definido) | Secreto opcional para autenticacion interna del sistema y flujos JWT/sesion. Generar con `openssl rand -hex 64` antes de habilitar esas funciones |
| `REQUIRE_MFA` | `false` | Requerir autenticacion multi-factor para autenticacion interna del sistema |
| `BROWSER_HEADLESS` | `true` | Ejecutar automatizacion del navegador en modo headless |
| `BROWSER_MAX_CONCURRENT` | `5` | Sesiones de navegador simultaneas maximas |

---

## Herramientas

El agente tiene mas de 40 herramientas integradas organizadas por categoria:

### Operaciones de Archivos
| Herramienta | Descripcion |
|-------------|-------------|
| `file_read` | Leer archivos con numeros de linea, paginacion offset/limit (limite 512KB) |
| `file_write` | Crear o sobrescribir archivos (limite 256KB, crea directorios automaticamente) |
| `file_edit` | Edicion buscar-y-reemplazar con verificacion de unicidad |
| `file_delete` | Eliminar un archivo individual |
| `file_rename` | Renombrar o mover archivos dentro del proyecto |
| `file_delete_directory` | Eliminacion recursiva de directorios (limite de seguridad de 50 archivos) |

### Busqueda
| Herramienta | Descripcion |
|-------------|-------------|
| `glob_search` | Buscar archivos por patron glob (max. 50 resultados) |
| `grep_search` | Busqueda de contenido con regex entre archivos (max. 20 coincidencias) |
| `list_directory` | Listado de directorio con tamanos de archivo |
| `code_search` | Busqueda semantica/vectorial via RAG -- consultas en lenguaje natural |
| `memory_search` | Buscar en la memoria persistente visible de conversaciones |

### Generacion de Codigo Strada
| Herramienta | Descripcion |
|-------------|-------------|
| `strada_analyze_project` | Escaneo completo del proyecto C# -- modulos, sistemas, componentes, servicios |
| `strada_create_module` | Generar scaffold completo de modulo (`.asmdef`, configuracion, directorios) |
| `strada_create_component` | Generar structs de componentes ECS con definiciones de campos |
| `strada_create_mediator` | Generar `EntityMediator<TView>` con bindings de componentes |
| `strada_create_system` | Generar esqueletos `SystemBase`/`JobSystemBase`/`BurstSystem` |

### Git
| Herramienta | Descripcion |
|-------------|-------------|
| `git_status` | Estado del arbol de trabajo |
| `git_diff` | Mostrar cambios |
| `git_log` | Historial de commits |
| `git_commit` | Staging y commit |
| `git_push` | Push al remoto |
| `git_branch` | Listar, crear o cambiar de rama |
| `git_stash` | Crear, aplicar, listar o descartar stash |

### .NET / Unity
| Herramienta | Descripcion |
|-------------|-------------|
| `dotnet_build` | Ejecutar `dotnet build`, parsear errores MSBuild en salida estructurada |
| `dotnet_test` | Ejecutar `dotnet test`, parsear resultados aprobado/fallido/omitido |

### Interaccion del Agente
| Herramienta | Descripcion |
|-------------|-------------|
| `ask_user` | No es una herramienta normal de accion del worker; solo se muestra al usuario cuando `clarification-review` confirma que de verdad hace falta |
| `show_plan` | No es una herramienta normal de accion del worker; solo se muestra como turno de revision del plan cuando el usuario pidio ver el plan primero |
| `switch_personality` | Cambia la personalidad del agente en tiempo de ejecucion (casual/formal/minimal/default) |

### Otros
| Herramienta | Descripcion |
|-------------|-------------|
| `shell_exec` | Ejecutar comandos shell (timeout 30s, lista de bloqueo de comandos peligrosos) |
| `code_quality` | Analisis de calidad de codigo por archivo o por proyecto |
| `rag_index` | Activar re-indexacion incremental o completa del proyecto |

---

## Comandos de Chat

Comandos slash disponibles en todos los canales de chat:

| Comando | Descripcion |
|---------|-------------|
| `/daemon` | Mostrar estado del daemon |
| `/daemon start` | Iniciar bucle de latido del daemon |
| `/daemon stop` | Detener bucle de latido del daemon |
| `/daemon triggers` | Mostrar disparadores activos |
| `/agent` | Mostrar estado del Agent Core |
| `/routing` | Mostrar estado de enrutamiento y preset |
| `/routing preset <nombre>` | Cambiar preset de enrutamiento (budget/balanced/performance) |
| `/routing info` | Mostrar decisiones de enrutamiento recientes, trazas de ejecucion reales, phase outcomes, adaptive phase scores y la telemetria identity-scoped de runtime self-improvement para el proyecto actual, incluyendo verifier clean rate, rollback pressure, retry count, token-cost telemetry, provider catalog freshness, official alignment / capability drift y artifact promotion telemetry |

---

## Pipeline RAG

El pipeline RAG (Retrieval-Augmented Generation) indexa tu codigo fuente C# para busqueda semantica.

**Flujo de indexacion:**
1. Escanea archivos `**/*.cs` en tu proyecto Unity
2. Divide el codigo estructuralmente -- encabezados de archivo, clases, metodos, constructores
3. Genera embeddings via Gemini Embedding 2.0 (por defecto), OpenAI (`text-embedding-3-small`), Ollama (`nomic-embed-text`) u otros proveedores -- soporta dimensiones Matryoshka para control flexible de tamano vectorial
4. Almacena vectores en el indice HNSW para busqueda rapida de vecinos mas cercanos aproximados
5. Se ejecuta automaticamente al inicio (en segundo plano, no bloqueante)

**Flujo de busqueda:**
1. La consulta se convierte en embedding usando el mismo proveedor
2. La busqueda HNSW devuelve `topK * 3` candidatos
3. El reranker puntua: similitud vectorial (60%) + coincidencia de palabras clave (25%) + bonus estructural (15%)
4. Los 6 mejores resultados (por encima de puntuacion 0.2) se inyectan en el contexto del LLM

**Nota:** El pipeline RAG actualmente solo soporta archivos C#. El chunker es especifico para C#.

---

## Capacidades de Canal

| Capacidad | Web | Telegram | Discord | Slack | CLI |
|-----------|-----|----------|---------|-------|-----|
| Mensajes de texto | Si | Si | Si | Si | Si |
| Adjuntos multimedia | Si (base64) | Si (foto/doc/video/voz) | Si (cualquier adjunto) | Si (descarga de archivo) | No |
| Vision (imagen→LLM) | Si | Si | Si | Si | No |
| Streaming (edicion in situ) | Si | Si | Si | Si | Si |
| Indicador de escritura | Si | Si | Si | No | No |
| Dialogos de confirmacion | Si (modal) | Si (teclado inline) | Si (botones) | Si (Block Kit) | Si (readline) |
| Soporte de hilos | No | No | Si | Si | No |
| Limitador de tasa (salida) | Si (por sesion) | No | Si (token bucket) | Si (ventana deslizante 4 niveles) | No |

### Streaming

Todos los canales implementan streaming con edicion in situ. La respuesta del agente aparece progresivamente mientras el LLM la genera. Las actualizaciones se regulan por plataforma para evitar limites de tasa (Discord: 1/seg, Slack: 2/seg).

### Autenticacion

- **Telegram**: Bloquea todo por defecto. Se debe configurar `ALLOWED_TELEGRAM_USER_IDS`.
- **Discord**: Bloquea todo por defecto. Se debe configurar `ALLOWED_DISCORD_USER_IDS` o `ALLOWED_DISCORD_ROLE_IDS`.
- **Slack**: **Abierto por defecto.** Si `ALLOWED_SLACK_USER_IDS` esta vacio, cualquier usuario de Slack puede acceder al bot. Configura la lista de permitidos para produccion.
- **Teams**: Bloquea todo por defecto. Configura `TEAMS_ALLOWED_USER_IDS` o `TEAMS_ALLOW_OPEN_ACCESS=true`.

---

## Seguridad

### Capa 1: Autenticacion de Canal
Listas de permitidos especificas por plataforma verificadas al llegar el mensaje (antes de cualquier procesamiento).

### Capa 2: Limitacion de Tasa
Ventana deslizante por usuario (minuto/hora) + topes globales diarios/mensuales de tokens y presupuesto en USD.

### Capa 3: Proteccion de Rutas
Cada operacion de archivo resuelve symlinks y valida que la ruta permanezca dentro del directorio raiz del proyecto. Mas de 30 patrones sensibles estan bloqueados (`.env`, `.git/credentials`, claves SSH, certificados, `node_modules/`).

### Capa 4: Seguridad de Medios
Todos los adjuntos multimedia son validados antes de su procesamiento: lista de MIME permitidos, limites de tamano por tipo (20 MB imagen, 50 MB video, 25 MB audio, 10 MB documento), verificacion de bytes magicos y proteccion SSRF en URLs de descarga.

### Capa 5: Sanitizacion de Secretos
24 patrones regex detectan y enmascaran credenciales en todas las salidas de herramientas antes de que lleguen al LLM. Cubre: claves OpenAI, tokens de GitHub, tokens de Slack/Discord/Telegram, claves AWS, JWTs, autenticacion Bearer, claves PEM, URLs de bases de datos y patrones genericos de secretos.

### Capa 6: Modo Solo Lectura
Cuando `READ_ONLY_MODE=true`, se eliminan 23 herramientas de escritura completamente de la lista de herramientas del agente -- el LLM ni siquiera puede intentar llamarlas.

### Capa 7: Confirmacion de Operaciones
Las operaciones de escritura (escritura de archivos, commits de Git, ejecucion de shell) pueden requerir confirmacion del usuario a traves de la interfaz interactiva del canal (botones, teclados inline, prompts de texto).

### Capa 8: Sanitizacion de Salida de Herramientas
Todos los resultados de herramientas se limitan a 8192 caracteres y se limpian de patrones de claves API antes de devolverse al LLM.

### Capa 9: RBAC (Interno)
5 roles (superadmin, admin, desarrollador, visualizador, servicio) con una matriz de permisos que cubre 9 tipos de recursos. El motor de politicas soporta condiciones basadas en tiempo, IP y condiciones personalizadas.

### Capa 10: Seguridad del Daemon
`DaemonSecurityPolicy` impone requisitos de aprobacion a nivel de herramienta para operaciones activadas por el daemon. Las herramientas de escritura requieren aprobacion explicita del usuario a traves del `ApprovalQueue` antes de su ejecucion.

---

## Dashboard y Monitoreo

### Dashboard HTTP (`DASHBOARD_ENABLED=true`)
Accesible en `http://localhost:3100` (solo localhost). Muestra: tiempo de actividad, conteo de mensajes, uso de tokens, sesiones activas, tabla de uso de herramientas, estadisticas de seguridad. Se actualiza automaticamente cada 3 segundos.

### Endpoints de Salud
- `GET /health` -- Sonda de actividad (`{"status":"ok"}`)
- `GET /ready` -- Verificacion profunda de disponibilidad: comprueba la salud de memoria y canales. Devuelve 200 (listo), 207 (degradado) o 503 (no listo)

### Prometheus (`ENABLE_PROMETHEUS=true`)
Metricas en `http://localhost:9090/metrics`. Contadores para mensajes, llamadas a herramientas, tokens. Histogramas para duracion de solicitudes, duracion de herramientas, latencia LLM. Metricas estandar de Node.js (CPU, heap, GC, event loop).

### Dashboard WebSocket (`ENABLE_WEBSOCKET_DASHBOARD=true`)
Metricas en tiempo real enviadas cada segundo. Soporta conexiones autenticadas, monitoreo por heartbeat y handlers de comandos/notificaciones registrados por la aplicacion. Si `WEBSOCKET_DASHBOARD_AUTH_TOKEN` esta configurado, usa ese bearer token; si no lo esta, el dashboard same-origin inyectado arranca con un token de alcance de proceso.

### Sistema de Metricas
`MetricsStorage` (SQLite) registra tasa de completitud de tareas, conteos de iteraciones, uso de herramientas y reutilizacion de patrones. `MetricsRecorder` captura metricas por sesion. El comando CLI `metrics` muestra metricas historicas.

---

## Despliegue

### Docker

```bash
docker-compose up -d
```

El `docker-compose.yml` incluye la aplicacion, el stack de monitoreo y el reverse proxy nginx.

Nginx publica el portal solo con una contrasena que usted crea antes (sin ella no arranca; las instalaciones existentes necesitan este paso al actualizar): vea la [guia de despliegue](docs/deployment/docker-compose.md#portal-password).

### Modo Daemon

```bash
# Operacion autonoma 24/7 con bucle de latido y disparadores proactivos
node dist/index.js daemon --channel web

# Auto-reinicio en caso de fallo con backoff exponencial (1s a 60s, hasta 10 reinicios)
node dist/index.js daemon --channel telegram
```

### Lista de Verificacion para Produccion

- [ ] Configurar `NODE_ENV=production`
- [ ] Configurar `LOG_LEVEL=warn` o `error`
- [ ] Configurar `RATE_LIMIT_ENABLED=true` con topes de presupuesto
- [ ] Configurar listas de permitidos de canales (especialmente Slack -- abierto por defecto)
- [ ] Configurar `READ_ONLY_MODE=true` si solo deseas exploracion segura
- [ ] Habilitar `DASHBOARD_ENABLED=true` para monitoreo
- [ ] Habilitar `ENABLE_PROMETHEUS=true` para recopilacion de metricas
- [ ] Generar un `JWT_SECRET` seguro
- [ ] Configurar limites de presupuesto del daemon (`RATE_LIMIT_DAILY_BUDGET_USD`)

---

## Pruebas

```bash
npm test                         # Suite completa predeterminada (por lotes para estabilidad)
npm run test:watch               # Modo observacion
npm test -- --coverage           # Con cobertura
npm test -- src/agents/tools/file-read.test.ts  # Archivo individual / paso dirigido
npm test -- src/dashboard/prometheus.test.ts    # Suite dirigida con el runner predeterminado
LOCAL_SERVER_TESTS=1 npm test -- src/dashboard/prometheus.test.ts src/dashboard/websocket-server.test.ts
npm run sync:check -- --core-path /path/to/Strada.Core  # Validar drift de la API de Strada.Core
npm run test:file-build-flow     # Flujo local de integracion .NET opt-in
npm run test:unity-fixture       # Flujo local opt-in de fixture Unity compile/test
npm run test:hnsw-perf           # Suite opt-in de benchmark / recall HNSW
npm run typecheck                # Verificacion de tipos TypeScript
npm run lint                     # ESLint
```

Notas:
- `npm test` usa un runner por lotes de Vitest con workers `fork` para evitar la ruta anterior de OOM en la suite completa.
- Las pruebas del dashboard que dependen de `socket bind` se omiten por defecto; usa `LOCAL_SERVER_TESTS=1` para validacion local real.
- `sync:check` valida el conocimiento de Strada.Core en Strada.Brain contra un checkout real; CI lo obliga con `--max-drift-score 0`.
- `test:file-build-flow`, `test:unity-fixture` y `test:hnsw-perf` son opt-in a proposito porque requieren herramientas locales de compilacion, un editor Unity con licencia o cargas pesadas de benchmark.
- `test:unity-fixture` puede fallar aunque el codigo generado sea correcto si el entorno local de Unity batchmode / licencias no esta sano.

---

## Estructura del Proyecto

```
src/
  index.ts              # Punto de entrada CLI (Commander.js)
  core/
    bootstrap.ts              # Secuencia de inicializacion completa -- delega a modulos auxiliares
    bootstrap-channels.ts     # Logica de inicializacion de canales
    bootstrap-memory.ts       # Inicializacion del subsistema de memoria
    bootstrap-providers.ts    # Inicializacion de proveedores LLM
    bootstrap-wiring.ts       # Cableado de servicios e inyeccion de dependencias
    bootstrap-stages.ts       # Re-exportaciones del directorio bootstrap-stages/
    bootstrap-stages/
      bootstrap-stages-types.ts # Tipos compartidos para etapas de bootstrap
      stage-agents.ts           # Etapa de inicializacion del subsistema de agentes
      stage-daemon.ts           # Etapa de inicializacion del subsistema daemon
      stage-finalization.ts     # Comprobaciones finales de inicio y disponibilidad
      stage-goals.ts            # Etapa de inicializacion del subsistema de objetivos
      stage-knowledge.ts        # Etapa de inicializacion de Knowledge/RAG
      stage-providers.ts        # Etapa de inicializacion de proveedores
      stage-runtime.ts          # Etapa de inicializacion de servicios de runtime
      index.ts                  # Re-exportacion barrel
    event-bus.ts              # TypedEventBus para comunicacion desacoplada orientada a eventos
    tool-registry.ts          # Instanciacion y registro de herramientas
  agents/
    orchestrator.ts                    # Bucle de agente PAOR, gestion de sesiones, streaming
    orchestrator-clarification.ts      # Manejo del flujo de clarificacion
    orchestrator-context-builder.ts    # Ensamblado del contexto de conversacion
    orchestrator-interaction-policy.ts # Aplicacion de la politica de interaccion
    orchestrator-phase-telemetry.ts    # Telemetria y metricas a nivel de fase
    orchestrator-runtime-utils.ts      # Utilidades auxiliares de runtime
    orchestrator-session-persistence.ts # Logica de guardado/restauracion de sesion
    orchestrator-supervisor-routing.ts  # Enrutamiento de delegacion al supervisor
    orchestrator-text-utils.ts          # Utilidades de procesamiento de texto
    agent-state.ts      # Maquina de estados de fase (Planificar/Actuar/Observar/Reflexionar)
    paor-prompts.ts     # Constructores de prompts conscientes de fase
    instinct-retriever.ts # Recuperacion proactiva de patrones aprendidos
    failure-classifier.ts # Categorizacion de errores y disparadores de replanificacion automatica
    autonomy/           # Recuperacion de errores, planificacion de tareas, auto-verificacion
    context/            # System prompt (base de conocimiento Strada.Core)
    providers/          # Claude, OpenAI, Ollama, DeepSeek, Kimi, Qwen, MiniMax, Groq + mas
    tools/              # 40+ implementaciones de herramientas mas turnos de interaccion del plano de control (ask_user, show_plan, switch_personality, ...)
    soul/               # Cargador de personalidad SOUL.md con recarga en caliente y anulaciones por canal
    plugins/            # Cargador de plugins externos
    multi/
      agent-manager.ts         # Ciclo de vida multi-agente y aislamiento de sesion
      agent-budget-tracker.ts  # Seguimiento de presupuesto por agente
      agent-registry.ts        # Registro central de agentes activos
      delegation/
        delegation-manager.ts  # Gestion del ciclo de vida de delegacion
        delegation-tool.ts     # Herramienta de delegacion para agentes
        tier-router.ts         # Enrutamiento de tareas en 4 niveles
  profiles/             # Archivos de perfiles de personalidad: casual.md, formal.md, minimal.md
  channels/
    telegram/           # Bot basado en Grammy
    discord/            # Bot discord.js con comandos slash
    slack/              # Slack Bolt (modo socket) con Block Kit
    teams/              # Canal Bot Framework (CloudAdapter)
    web/                # Canal web Express + WebSocket
    cli/                # REPL Readline
  web-portal/           # UI de chat React + Vite (tema oscuro/claro, carga de archivos, streaming, pestana dashboard, panel lateral)
  memory/
    file-memory-manager.ts   # Backend legado: JSON + TF-IDF (respaldo)
    unified/
      agentdb-memory.ts        # Backend activo: SQLite + HNSW, auto-clasificacion en 3 niveles
      agentdb-sqlite.ts        # Operaciones SQLite y helpers de consulta
      agentdb-vector.ts        # Operaciones del indice vectorial HNSW
      agentdb-tiering.ts       # Logica de auto-clasificacion en 3 niveles
      agentdb-retrieval.ts     # Recuperacion y busqueda en memoria
      agentdb-time.ts          # Decaimiento temporal y puntuacion
      agentdb-adapter.ts       # Adaptador IMemoryManager para AgentDBMemory
      user-profile-store.ts    # Persistencia del perfil de usuario
      session-summarizer.ts    # Generacion de resumenes de sesion
      task-execution-store.ts  # Almacenamiento del historial de ejecucion de tareas
      hnsw-write-mutex.ts      # Proteccion de escritura concurrente en HNSW
      sqlite-pragmas.ts        # Configuracion de PRAGMAs de SQLite
      migration.ts             # Migracion de FileMemoryManager legado -> AgentDB
      consolidation-engine.ts  # Consolidacion de memoria en inactividad con clustering HNSW
      consolidation-types.ts   # Definiciones de tipos e interfaces de consolidacion
    decay/                    # Sistema de decaimiento exponencial de memoria
  rag/
    rag-pipeline.ts     # Orquestacion de indice + busqueda + formato
    chunker.ts          # Chunking estructural especifico para C#
    hnsw/               # Almacen de vectores HNSW (hnswlib-node)
    embeddings/         # Proveedores de embeddings OpenAI y Ollama
    reranker.ts         # Reranking ponderado (vector + palabra clave + estructura)
  learning/
    pipeline/
      learning-pipeline.ts  # Deteccion de patrones, creacion de instintos, propuestas de evolucion
      learning-queue.ts     # Procesador asincrono serial para aprendizaje orientado a eventos
      embedding-queue.ts    # Generacion asincrona acotada de embeddings
    scoring/
      confidence-scorer.ts  # Confianza hibrida ponderada (5 factores), Elo, intervalos de Wilson
    matching/
      pattern-matcher.ts    # Coincidencia de patrones por palabras clave + semantica
    hooks/
      error-learning-hooks.ts  # Hooks de captura de errores/resoluciones
    storage/
      learning-storage.ts  # Almacenamiento SQLite para instintos, trayectorias, patrones
      migrations/          # Migraciones de esquema (procedencia entre sesiones)
    chains/
      chain-detector.ts    # Deteccion de secuencias recurrentes de herramientas
      chain-synthesizer.ts # Generacion de herramientas compuestas basada en LLM
      composite-tool.ts    # Herramienta compuesta ejecutable
      chain-validator.ts   # Validacion post-sintesis, retroalimentacion en tiempo de ejecucion
      chain-manager.ts     # Orquestador de ciclo de vida completo
  goals/
    goal-decomposer.ts  # Descomposicion de objetivos basada en DAG (proactiva + reactiva)
    goal-executor.ts    # Ejecucion paralela por olas con presupuestos de fallo
    goal-validator.ts   # Deteccion de ciclos en DAG con algoritmo de Kahn
    goal-storage.ts     # Persistencia SQLite para arboles de objetivos
    goal-progress.ts    # Seguimiento y reporte de progreso
    goal-resume.ts      # Reanudacion de arboles de objetivos interrumpidos tras reinicio
    goal-renderer.ts    # Visualizacion del arbol de objetivos
  daemon/
    heartbeat-loop.ts   # Bucle central tick-evaluar-disparar
    trigger-registry.ts # Registro y ciclo de vida de disparadores
    daemon-storage.ts   # Persistencia SQLite para estado del daemon
    daemon-events.ts    # Definiciones de eventos tipados para el subsistema daemon
    daemon-cli.ts       # Comandos CLI para gestion del daemon
    budget/
      budget-tracker.ts # Seguimiento de presupuesto diario en USD
    resilience/
      circuit-breaker.ts # Circuit breaker por disparador con backoff exponencial
    security/
      daemon-security-policy.ts  # Requisitos de aprobacion de herramientas para el daemon
      approval-queue.ts          # Cola de solicitudes de aprobacion con expiracion
    dedup/
      trigger-deduplicator.ts    # Deduplicacion por contenido + enfriamiento
    triggers/
      cron-trigger.ts        # Programacion con expresiones cron
      file-watch-trigger.ts  # Monitoreo de cambios en el sistema de archivos
      checklist-trigger.ts   # Items de checklist con fecha de vencimiento
      webhook-trigger.ts     # Endpoint de webhook HTTP POST
      deploy-trigger.ts      # Disparador de condiciones de despliegue con puerta de aprobacion
    deployment/
      deployment-executor.ts # Ejecucion de despliegue con rollback
      readiness-checker.ts   # Validacion de disponibilidad pre-despliegue
    reporting/
      notification-router.ts # Enrutamiento de notificaciones basado en urgencia
      digest-reporter.ts     # Generacion de resumenes periodicos
      digest-formatter.ts    # Formateo de reportes de resumen para canales
      quiet-hours.ts         # Almacenamiento en buffer de notificaciones no criticas
  identity/
    identity-state.ts   # Identidad persistente del agente (UUID, conteo de arranques, tiempo activo)
    crash-recovery.ts   # Deteccion de fallos y contexto de recuperacion
  tasks/
    task-manager.ts     # Gestion del ciclo de vida de tareas
    task-storage.ts     # Persistencia SQLite de tareas
    background-executor.ts # Ejecucion de tareas en segundo plano con integracion de objetivos
    message-router.ts   # Enrutamiento de mensajes al orquestador
    command-detector.ts # Deteccion de comandos slash
    command-handler.ts  # Ejecucion de comandos
  metrics/
    metrics-storage.ts  # Almacenamiento SQLite de metricas
    metrics-recorder.ts # Captura de metricas por sesion
    metrics-cli.ts      # Comando CLI para visualizacion de metricas
  utils/
    media-processor.ts  # Descarga de medios, validacion (MIME/tamano/bytes magicos), proteccion SSRF
  security/             # Auth, RBAC, proteccion de rutas, limitador de tasa, sanitizacion de secretos
  intelligence/         # Parsing C#, analisis de proyecto, calidad de codigo
  dashboard/            # Dashboards HTTP, WebSocket, Prometheus
  config/               # Configuracion de entorno validada con Zod
  validation/           # Esquemas de validacion de entrada
```

---

## Contribuir

Consulta [CONTRIBUTING.md](CONTRIBUTING.md) para la configuracion de desarrollo, convenciones de codigo y directrices para PR.

Consulta la [guia de creacion de skills](CONTRIBUTING.md#creating-a-skill) para crear y publicar tus propios skills.

Consulta [AGENTS.md](AGENTS.md) para convenciones de codigo detalladas, patrones de arquitectura y directrices especificas para agentes utilizados al trabajar con asistentes de programacion de IA en este repositorio.

Consulta [CHANGELOG.md](CHANGELOG.md) para el historial de versiones y los cambios que rompen compatibilidad.

---

## Licencia

Licencia MIT - consulta [LICENSE](LICENSE) para mas detalles.
