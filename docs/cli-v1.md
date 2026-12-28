# `apsis inspect` y `apsis plan` — contrato local JSON v1

For the opt-in Matroska inventory, see [Inventory v1](#inventory-v1). The basic inspection and planning behavior below is unchanged.

`inspect` describe **lo que ve el motor** en un archivo. `plan` contesta **qué decidiría el planificador legacy** para ese archivo y un perfil explícito. Ambos son de solo lectura. Ni un resultado `noop` ni una acción `copy` certifican que sea seguro transformar el archivo. Esta especificación define la interfaz a implementar; no describe un escritor ni el protocolo distribuido.

## Invocación

```text
apsis inspect [--] ARCHIVO
apsis inspect --inventory-v1 [--] ARCHIVO
apsis plan --config PERFILES.toml --profile NOMBRE [--] ARCHIVO
```

- Una invocación, un archivo multimedia local regular y legible. Se aceptan rutas UTF-8 absolutas o relativas al directorio actual; `--` permite desambiguar nombres con guion. No se acepta `-` (stdin), URI, directorio, dispositivo, FIFO, lista de archivos ni JSON de ffprobe como entrada. Se resuelven enlaces simbólicos al destino regular. `input`, la ruta del planificador y el `path` de CEL son la misma ruta absoluta canonizada UTF-8; el sufijo es el del destino, no el del enlace. Se presupone un archivo estable durante la consulta; esto no verifica su identidad para un uso posterior.
- `--config` y `--profile` son obligatorios una sola vez en `plan`, en cualquier orden; no se admiten en `inspect`. El nombre es una clave no vacía, exacta y sensible a mayúsculas. No hay perfil implícito, autodetección por biblioteca, búsqueda en `$HOME` ni flags de hardware, ejecución, `--force` o destino. JSON es el único formato, sin `--json` obligatorio. Las invocaciones fuera de esta gramática devuelven `usage`; no deben imprimir ayuda textual en stdout.
- Solo TOML local regular y legible en UTF-8 (máximo 1 MiB = 1 048 576 bytes). Se admite un archivo de perfiles o la sección `profiles` de un `scheduler.toml`: parsear el TOML, seleccionar `profiles[NOMBRE]` y deserializar **esa tabla** como `apsis_engine::Profile`. Los únicos bloques raíz adicionales admitidos son `library` y `reconcile`; se ignora su contenido, no se cargan rutas ni se exigen bibliotecas. El CLI no es un validador del scheduler completo ni valida perfiles no seleccionados. Un `Profile` desnudo con `[video]` en la raíz, `worker.toml`, YAML de Unmanic y `.env` no son formatos de configuración de este contrato.

Ejemplo completo de `perfiles.toml`; las cuatro tablas y `video.codec` son necesarias. Los valores omitidos dentro de las tablas usan los defaults del motor; las claves desconocidas del perfil seleccionado son errores.

```toml
[profiles.demo.video]
codec = "hevc"
skip_codecs = ["hevc"]
[profiles.demo.audio]
[profiles.demo.subtitles]
[profiles.demo.output]
container = "mkv"

[[profiles.demo.rule]]
when = "video != null && video.height >= 2160"
set = { "video.codec" = "av1" }
```

## Qué se calcula y con qué límites

1. Validar argumentos; en `plan` leer el perfil y llamar a `validate_rules` sobre todas sus reglas (incluidas las que no coincidirán). Resolver y comprobar el medio antes de lanzar un proceso. No aplicar marcas ignore, estado Done, cachés por `mtime:size` ni reglas de descubrimiento del coordinador.
2. Hacer **una** consulta de metadatos con un `ffprobe` de confianza disponible en `PATH` o empaquetado. Pasar la ruta como un argumento, sin shell, stdin cerrado, salida JSON `show_streams` + `show_format`, sin volcado de paquetes, frames o datos binarios. Alcance mínimo v1: contenedores autocontenidos Matroska/WebM y familia MOV/MP4. Restringir protocolos a `file` y demuxers a esas familias; no abrir listas de reproducción, scripts, referencias externas MOV ni recursos de red. No basta con comprobar el sufijo. Sin reportes a archivo (tampoco por `FFREPORT`), FFmpeg de transcodificación, GPU, escrituras auxiliares ni callbacks. No se ofrece aislamiento para analizar multimedia hostil ni se demuestra que un sistema de archivos montado sea físicamente local.
3. Por proceso: **30 s** de reloj monotónico desde el lanzamiento, **8 MiB** para stdout y **64 KiB** para stderr (flujos independientes, límites inclusivos). Drenar ambos mientras corre, contando bytes antes de acumularlos; con exceso o vencimiento, terminar y recoger al hijo, cerrar tuberías y descartar la captura. No usar `Command::output()` sin cotas, no reintentar, no parsear una salida truncada. Son límites de la consulta externa, no de la talla o duración del medio ni un plazo total para evaluar un TOML/CEL de confianza.
4. Solo con salida 0 del probe, UTF-8 y JSON completo: exigir un objeto con `streams` de tipo array (puede estar vacío), usar `apsis_engine::parse_probe` y rechazar duración no finita. No usar directamente `probe_file` de `probe-exec`: en la base no impone estos límites. `inspect` termina aquí. Un medio legible sin vídeo no es un error de parseo; un demuxer rechazado o un ffprobe fallido no se convierte en «sin vídeo».
5. En `plan`, usar el mismo [contexto CEL v1](../specs/004-rich-profiles-cel/contracts/cel-context.md) que `crates/coordinator/src/reconcile.rs`: `video` opcional, `audio`, `subtitles` de `Probe`; `path` como arriba, `container` = extensión en minúsculas ASCII sin punto o `""` (no `format_name`), `duration` en segundos de `Probe`, `size` = tamaño del medio en bytes, representable como `i64`. Con reglas, `build_context` y `resolve_effective_profile`: `when` booleano sobre los mismos hechos de entrada, orden declarado, gana el último `set` de una clave; solo las cadenas `${…}` son expresiones en `set`, el resto son literales. Se revalida el perfil resultante. Un error estático o por archivo **no** permite volver al perfil base. Sin reglas se usa el perfil base. Llamar una vez a `plan_with` con el perfil efectivo y `force = false`. Nada consulta NATS/KV, carga Unmanic o crea jobs; la biblioteca pura `apsis-engine` basta para esta lógica.

## Salida pública

Una respuesta manejada = **un objeto JSON UTF-8 y LF en stdout**, también para errores de argumentos, sin BOM, banner, color, progreso ni stack trace. stderr puede contener diagnóstico humano breve; su texto no es API. No volcar TOML, entorno, argv ni stderr crudo del hijo. Si stdout está roto o el proceso muere externamente no se garantiza respuesta. El orden de claves y el espaciado son irrelevantes. Clientes v1 deben comprobar `schema_version`, `ok` y `command`, ignorar claves adicionales y no interpretar un valor de estado desconocido como éxito operativo.

| Campo | Contrato |
|---|---|
| `schema_version` | Entero `1`. Quitar/renombrar campos, cambiar sus tipos o el significado de un estado requiere otra versión. |
| `command` | `"inspect"` o `"plan"`; `null` solo en error sin subcomando reconocido. |
| `ok` | Booleano. `true` incluye exactamente `result`, no `error`; `false` incluye exactamente `error`, no `result`. |
| `result.input` | Ruta del medio según la regla anterior; presente en ambos éxitos. |
| `error` | `{ "code": string, "message": string }`. `code` estable (tabla de salidas); `message` humano no vacío, sin contrato de idioma o texto exacto. Sin resultados parciales. |

### `inspect`: inventario parcial

`result` contiene `input`, `duration` (número finito de segundos; `0` si falta), `video` (primer vídeo del probe o `null`), `audio` y `subtitles` (arrays en orden del probe, `[]` si no hay). Esta es la proyección v1 de `Probe`/`StreamInfo`; las claves de cada fila son obligatorias:

| Fila | Campos y tipos |
|---|---|
| Vídeo | `index`, `width`, `height`, `bitrate`, `bit_depth` enteros no negativos; `codec`, `color_transfer` cadenas |
| Audio | `index`, `channels` enteros no negativos; `codec`, `language`, `title` cadenas; `is_default` booleano |
| Subtítulo | `index` entero no negativo; `codec`, `language`, `title` cadenas; `is_default`, `forced` booleanos |

`index` es el índice absoluto de ffprobe en **esta** entrada, no un UID persistente. El motor usa cadenas vacías para etiquetas ausentes y `0` para magnitudes desconocidas como `bitrate` (bits/s); `bit_depth` puede ser inferido o tomar el default 8, no es una medición garantizada. No normalizar idiomas ni inferir roles. Un vídeo de portada puede ser el primero. No se emiten filas para vídeos secundarios, adjuntos, capítulos, fuentes, datos, UID Matroska, disposiciones no modeladas o metadatos DV. Su ausencia del JSON **no prueba** su ausencia del archivo.

Ejemplo sintético (presentado con sangría solo por legibilidad):

```json
{
  "schema_version": 1, "command": "inspect", "ok": true,
  "result": {
    "input": "/fixtures/clip.mkv", "duration": 2.5,
    "video": {"index": 0, "codec": "h264", "width": 1280, "height": 720, "bitrate": 0, "bit_depth": 8, "color_transfer": ""},
    "audio": [], "subtitles": []
  }
}
```

### `plan`: vista previa legacy, no receta

`result` contiene `input`, `profile` (nombre seleccionado), `mode` (constante `"legacy_preview"`), `status`, `video`, `reasons` y `skip_reason`. No se serializa `FilePlan` entero. Derivar `status` de `FilePlan.status`, **no de `should_skip`**:

| `FilePlan.status` | `result.status` | Lectura correcta |
|---|---|---|
| `unsupported` | `unsupported` | El motor no puede planificar, p. ej. no hay vídeo. También tiene `should_skip=true`, pero nunca es `noop`. |
| `compliant` | `noop` | El motor omitiría el archivo por conformidad **o por umbral**, incluso si detectó diferencias. No significa «preservación verificada». |
| `changes_required` | `changes_required` | El motor detectó cambios bajo este perfil; no autoriza a ejecutarlos. |

- `video` es la proyección `VideoPlan`: `source_index` (entero no negativo o `null`), `source_codec` (cadena o `null`), `target_codec` (`hevc` o `av1` del perfil efectivo), `action` (`copy`, `encode`, `unsupported`). Es una decisión preliminar: un umbral puede dar `noop` aunque aquí aparezca `encode`.
- `reasons` es la secuencia del motor, sin ordenar ni deduplicar: objetos `{code,scope,message}` con cadenas. `scope`: `video`, `audio`, `subtitles`, `container`, `general`. Códigos actuales: `video_codec_mismatch`, `container_mismatch`, `audio_track_count_changed`, `audio_track_changed`, `subtitle_track_count_changed`, `subtitle_track_changed`, `no_video_stream`. No usar `message` como regla de negocio; una razón no es una operación sobre una pista. El listado puede estar vacío o contener diferencias en un `noop` por umbral.
- `skip_reason` es `null` si el motor no da `FilePlan.skip_reason`; de lo contrario, `{kind,detail}`, con `kind` = `compliant_codec`, `resolution_below` o `bitrate_below` y `detail` cadena del motor. El motivo positivo de omisión se distingue de `reasons`.

Ejemplos con el TOML anterior: el clip H.264 de `inspect` requiere cambio; el segundo archivo tiene únicamente audio y no se puede planificar.

```json
{
  "schema_version": 1, "command": "plan", "ok": true,
  "result": {
    "input": "/fixtures/clip.mkv", "profile": "demo", "mode": "legacy_preview", "status": "changes_required",
    "video": {"source_index": 0, "source_codec": "h264", "target_codec": "hevc", "action": "encode"},
    "reasons": [{"code": "video_codec_mismatch", "scope": "video", "message": "video codec h264 not in skip_codecs ['hevc']"}],
    "skip_reason": null
  }
}
```

```json
{
  "schema_version": 1, "command": "plan", "ok": true,
  "result": {
    "input": "/fixtures/audio.mkv", "profile": "demo", "mode": "legacy_preview", "status": "unsupported",
    "video": {"source_index": null, "source_codec": null, "target_codec": "hevc", "action": "unsupported"},
    "reasons": [{"code": "no_video_stream", "scope": "video", "message": "no video stream present"}],
    "skip_reason": null
  }
}
```

Con un vídeo HEVC ya aceptado y sin otras diferencias, el resultado es distinto:

```json
{
  "schema_version": 1, "command": "plan", "ok": true,
  "result": {
    "input": "/fixtures/compliant.mkv", "profile": "demo", "mode": "legacy_preview", "status": "noop",
    "video": {"source_index": 0, "source_codec": "hevc", "target_codec": "hevc", "action": "copy"},
    "reasons": [], "skip_reason": {"kind": "compliant_codec", "detail": "hevc"}
  }
}
```

El plan no entrega mapas de pistas, rutas de salida, comandos, argumentos ejecutables, acciones de retag o eliminación ni garantías de que un backend materialice el perfil. La selección legacy puede descartar audios/subtítulos, confundir comentarios, cambiar títulos/defaults o dejar el resultado sin audio; no hay aquí verificación de equivalencia ni autorización de limpieza. `replace_original` (sea `true` o `false`) no cambia el carácter de solo lectura. El parche de motor de esta iteración cambia la ruta derivada en modo copia, limita `video.bit_depth` a 8/10 y puede pedir `encode` por HDR→SDR con `hdr_policy = "tonemap"` incluso cuando el codec figura en `skip_codecs`; no añade pistas al inventario. Las decisiones siguen el motor integrado, no se reproducen por separado. Opciones como `crop=auto`, `extract`, `vmaf` o `custom_args` no convierten una preview en una prueba de capacidad. Este JSON **no** es un `Job`, un `FilePlan` reinyectable, la salida cruda de ffprobe o un sustituto de la verificación previa a una migración.

## Terminación y errores

| Exit | `error.code` | Situación |
|---:|---|---|
| 0 | — | Resultado válido; en `plan` los tres estados salen con 0. No usar el exit como decisión de procesar. |
| 2 | `usage` | Subcomando o argumentos inválidos, opción repetida, falta valor obligatorio. |
| 3 | `input` | Medio inválido, inexistente, no legible/no regular, tamaño no representable, ruta no UTF-8, URI o stdin. |
| 4 | `profile` | Archivo de config inválido/inaccesible/excesivo, TOML, nombre inexistente, esquema del perfil o validación CEL estática. |
| 5 | `probe_unavailable`, `probe_failed`, `probe_invalid`, `probe_limit`, `probe_timeout` | Respectivamente no se pudo lanzar el probe; hijo fallido (incl. demuxer no admitido); UTF-8/JSON/estructura/duración inválidos; exceso de stdout o stderr; plazo agotado. |
| 6 | `override` | Fallo CEL/contexto o perfil efectivo inválido al evaluar este archivo. |
| 1 | `internal` | Otro fallo interno manejado; nunca convertirlo en un resultado válido. |

```json
{"schema_version":1,"command":"plan","ok":false,"error":{"code":"probe_timeout","message":"El probe superó el límite de 30 s."}}
```

## Inventory v1

`apsis inspect --inventory-v1 [--] FILE` is a separate, read-only Linux mode for a single regular Matroska file. It takes no profile or library. Plain `inspect` and `plan` still need only ffprobe. The Nix CLI package supplies both tools; Cargo users need trusted `mkvmerge` and `ffprobe` on PATH and Linux procfs.

The CLI checks for one Matroska document type inside a finite header of at most 4,096 bytes. This is **not** a scan of all Segment children. It pins the source read-only and compares device, inode, size, mtime and ctime for the descriptor and both input names across observations. Each probe reads from the beginning via `/proc/self/fd/0`. The two probes run sequentially, each with a 30-second deadline, 8 MiB stdout and 64 KiB stderr ceilings. Even a successful exit with nonempty stderr fails this mode. More than 65,536 possible track/stream pairs fails before matching; results are never trimmed to force a unique match.

The JSON v1 envelope uses `command: "inspect"`. On success `result` contains `input`, `mode: "inventory_v1"`, `inventory` and `languages`. Inspect both blocker lists before interpreting individual rows. `ok: true` means metadata was obtained, not that every track was identified or that the file is safe to change. The report contains private paths, titles and raw metadata; keep it out of shared logs.

For example, `spa` and a title of `Castellano` without other uncertainty give this subset of a `languages.by_uid` entry:

```json
{"language":"es","region":null,"inferred_variant":"es-ES","state":"uncertain","reasons":["region_unconfirmed"]}
```

`title_sources` identifies tools reporting a title. Follow the [inventory contract](../specs/007-media-intelligence/contracts/inventory.md) to find the original observations. UIDs are decimal strings, not stream indices. An inferred variant is neither declared coverage nor an instruction to retag. This report does not select an original track, make policy decisions or verify preservation.

Exit 2 and 3 retain their usage and input meanings. Exit 5 distinguishes unsupported format, source change, missing tools, diagnostics, invalid metadata, limits, timeout and cancellation. During capture, SIGINT or SIGTERM cancels the observation and the direct child is killed and reaped. Errors never include a partial inventory. The limits are not a sandbox for hostile media.

### Physical evidence boundary (008)

The Unix engine method `media::reader::read_observation` is **not invoked** by `inspect`, `inspect --inventory-v1` or `plan`. Their JSON and cost model are unchanged. This library-only operation takes a caller-pinned regular file, its expected identity and a cancellation callback. It checks finite outer envelopes and exact track declarations, not packet contents, checksums, playability or edit safety. Callers must still validate path ownership and coordinate concurrent writers.

A successful observation keeps physical declarations separate from effective language defaults and detects late duplicate track tables. Identity changes, cooperative cancellation, unreadable ranges, unsupported layouts and [budget overruns](../specs/008-matroska-reader/contracts/observation.md) yield no partial tracks. The [local lab](../specs/008-matroska-reader/quickstart.md) covers synthetic inputs and pinned historical test fixtures, not a production library or network storage.

## Pruebas de aceptación de la implementación

Solo fixtures sintéticas CPU en directorio temporal; para temporización, bytes y fallos, sustituir `ffprobe` en el entorno de prueba por un doble controlado. Comparar objetos, códigos y tipos, no el texto humano o el orden de claves.

| Caso | Resultado exigido |
|---|---|
| MKV sintético; nombre con espacios/guion, enlace y extensión en mayúsculas | Un argumento de archivo sin shell; `input` y CEL concuerdan con la ruta resuelta; parsear todo stdout como un solo JSON. `inspect` no necesita config. |
| Dos vídeos, audio y subtítulo con índices no consecutivos y un adjunto | Primer vídeo solamente; índices y orden originales en los arrays, sin inventar el segundo vídeo o el adjunto. Comprobar títulos con comillas/saltos de línea como valores JSON. |
| H.264/720p y H.264/2160p con el TOML de ejemplo | `changes_required` en ambos; `video.target_codec` respectivamente `hevc` y `av1`. Dos reglas coincidentes que escriben el mismo campo: gana la última. |
| HEVC en MKV, en `skip_codecs`, sin otras diferencias | `noop`; `reasons=[]`, `skip_reason` de tipo `compliant_codec` con detalle `hevc`. H.264 bajo un umbral activo: también `noop`, pero conserva razón de discrepancia y `skip_reason` del umbral. |
| MKV solo audio; perfil sin reglas o con predicado que admita vídeo nulo | `inspect`: `video=null`; `plan`: `unsupported`, `no_video_stream`, `skip_reason=null`, exit 0. Una regla que falle al acceder a vídeo nulo da `override`, no `noop`. |
| Sintaxis CLI incorrecta; FIFO/directorio/URL; TOML mal escrito, perfil omitido/desconocido o CEL inválido | `usage`/2 (también si falta `--profile`), `input`/3 o `profile`/4 según corresponda; sin plan parcial ni ffprobe ante un error estático. Regla válida en canario cuyo valor por archivo sale de rango: `override`/6. |
| Probe ausente, exit no cero, JSON truncado o sin `streams`, hijo bloqueado, cualquiera de las dos tuberías pasa su límite por un byte | Error específico, exit 5, ningún resultado. Aceptar captura válida exactamente en el límite. Hijo terminado y recogido al agotar tiempo o bytes; el relleno en stderr no bloquea la lectura de stdout. |
| Playlist disfrazada de MKV, perfil con `replace_original=true` o `custom_args`; entorno sin broker, Unmanic, GPU ni `ffmpeg` | Rechazar la playlist sin seguir referencias. Las consultas sobre el MKV válido siguen funcionando. Sin otros procesos multimedia, conexiones, cambios en contenido, renombrados ni archivos añadidos al directorio de entrada. |

Referencias de implementación: [`Probe` y `parse_probe`](../crates/engine/src/probe.rs), [`Profile`](../crates/engine/src/config.rs), [resolución CEL](../crates/engine/src/overrides.rs), [`FilePlan` y estados](../crates/engine/src/plan.rs), [orden en el coordinador](../crates/coordinator/src/reconcile.rs).
