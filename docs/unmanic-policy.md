# Cinco perfiles de consulta para Unmanic

El [ejemplo TOML](../examples/unmanic/apsis.toml) expresa preferencias entre pistas **que se conservan**. No es la configuración del plugin en vivo. `apsis_engine::policy::compile_policy` comprueba el documento entero: referencias, herencia, plantillas y predicados CEL, incluso definiciones no utilizadas. Es la función de admisión de las tres consultas; `resolve_document` por sí sola solo comprueba la estructura. Ninguno de los comandos produce trabajos.

## Qué cambia entre bibliotecas

| ID lógico | Perfil resuelto |
|---|---|
| `movies` (películas), `tv` (series), `documentaries` (documentales) | Heredan `base`: tanto en audio como en subtítulos, el orden es `es-ES`, `en`, `es-419`, `es-MX`. El formato de título de audio es el mismo en las tres. Ser Matroska no es motivo de revisión. |
| `kids` (infantil) | Hereda `tv`, incluida la preferencia por audio original corroborado. No se presupone que una pista sea doblaje porque el contenido sea infantil. |
| `anime` | Prefiere `ja` para audio, seguido del orden de base. Para subtítulos mantiene primero `es-ES` y `en`, seguidos de `ja` y las variantes latinas. Los estilos de título son los mismos que en películas. |

`base` es un perfil compartido, no una biblioteca seleccionable. Solo cuentan las asociaciones de `[libraries]`: un ID desconocido **no** elige `base` ni se deduce de la carpeta o del nombre del archivo. Omitir un campo hereda su valor y origen; escribir una lista la reemplaza entera, incluso si es `[]`. Por ejemplo, `kids.rules` procede de `base`, mientras que `anime.audio_order` procede de `anime`.

## Títulos que pide el ejemplo

Los ejemplos siguientes describen la presentación deseada, no resultados de una ejecución. Suponen una pista inequívocamente identificada, sin título significativo que proteger ni colisión con otras pistas.

| Hechos corroborados | Presentación |
|---|---|
| Audio `en`, AAC, layout estéreo | «Inglés (AAC 2.0)» en **cualquier** biblioteca. Tener dos canales no demuestra por sí solo el layout. |
| Subtítulo `es-ES`, rol único `forced` | «Español (Forzados)». Para `sdh` y `closed_captions` las etiquetas configuradas son «SDH» y «CC» respectivamente. |
| Subtítulo `es-MX`, rol único `full` | «Español Latino», sin «Completos», también en anime. Solo el predicado explícito `subtitle.role == 'full'` selecciona la plantilla de solo idioma. |
| Subtítulo con rol ausente, mixto o contradictorio | Conservar el nombre y revisar. No asumir `full` por ausencia de un flag ni recurrir a un título de solo idioma. |

**Hoy el binder no ofrece propuestas de renombre para ningún subtítulo.** Los flags o la declaración de rol que permiten conocerlo también protegen la pista; si no se acredita un rol único, el evaluador se abstiene. Esto incluye `forced` y `sdh` incluso sin título previo, y «Full» aunque ambas lecturas coincidan. Las filas de subtítulos de la tabla son ejemplos de estilo: una interfaz futura podría mostrar esa presentación por separado, sin que mostrarla autorice editar el título protegido.

La plantilla general de subtítulos exige `{language}` **y** `{role}`. Los rótulos vienen del TOML, no acreditan el rol ni la región. Si falta un hecho o una etiqueta, hay conflicto o el título existente es significativo, se debe conservar el nombre. No generar sufijos para romper empates ni extraer hechos leyendo el título a la inversa.

## Qué no es un fallback automático

- El orden de idiomas es una clasificación por **tag exacto** entre pistas retenidas, no una cadena de sustitución. Si no se observa `es-ES`, `en` no se convierte en español ni en audio por defecto. Un empate o idioma no listado conserva el orden relativo. `outside_subtitle_review` está vacío: no se pide revisión solo por idioma. `coverage_variants` pide filas de informe, no completar cupos cambiando o eliminando pistas.
- `es-MX` y `es-419` tienen etiquetas configurables idénticas («Español Latino») pero siguen siendo tags distintos. `es-ES` tiene la etiqueta «Español»; `en` y `ja`, «Inglés» y «Japonés». `spa` solo acredita la base `es`, para la que este ejemplo no declara etiqueta. Nunca sustituir una región por otra ni convertir `spa` en `es-ES`.
- Se conserva siempre el audio original. `prefer_original_audio = true` expresa en los cinco perfiles una preferencia adicional por el original **solo cuando hay evidencia positiva y única**. Si falta, no identificarlo por idioma, disposición `default` ni posición. Tampoco modificar flags, eliminar doblajes, pistas de accesibilidad o desconocidas, ni tocar adjuntos o capítulos para satisfacer un orden.
- Una revisión por falta de evidencia no autoriza a probar un estilo alternativo, recurrir al plugin anterior, escribir metadatos ni encolar un trabajo.

La [prueba de perfiles](../crates/engine/tests/unmanic_profiles.rs) usa los bytes del TOML publicado y la API estructural pública; la [prueba de la CLI](../crates/cli/tests/policy_contract.rs) compara la explicación de extremo a extremo con la API de evaluación. Ninguna requiere plugin, GPU ni servicios.

## Interfaz CLI de consulta

```sh
apsis policy validate --config examples/unmanic/apsis.toml
apsis policy explain --config examples/unmanic/apsis.toml --library kids -- muestra.mkv
apsis policy plan --config examples/unmanic/apsis.toml --library kids -- muestra.mkv
```

Para una demostración reproducible sin medios de usuario, `python3 -IB crates/cli/tests/policy_demo.py /ruta/al/binario/apsis` genera un MKV de un segundo con FFmpeg (CPU) y MKVToolNix en un directorio temporal privado. Consulta las cinco bibliotecas, comprueba las abstenciones por rango dinámico y rol y verifica que el archivo y el directorio no han cambiado durante las consultas. No inicia Unmanic.

`validate` solo abre un TOML UTF-8 local regular de hasta 64 KiB, sin sondeos. Devuelve `status: "valid"`, `policy_version: 1`, `revision` (64 dígitos hex) y `libraries` (objeto ID lógico → ID de perfil). La revisión identifica los **bytes** y el dominio del contrato, no la equivalencia semántica. Se compila una vez por proceso, sin recargar entre selección y evaluación. No se busca YAML, TOML histórico, política implícita ni última revisión válida.

`explain` y `plan` requieren Linux con procfs, `mkvmerge` y `ffprobe` de confianza en `PATH`, y un ID lógico explícito presente en `libraries`. La opción `--` separa la ruta de las opciones; no se admite stdin, URI ni captura proporcionada por el cliente. Primero se compila y selecciona la biblioteca; solo entonces se abre el medio. El lector comprueba DocType EBML Matroska, fija un descriptor de solo lectura y coteja identidad de descriptor y nombres antes, entre y después de las dos observaciones. Cada herramienta consulta **una** vez ese descriptor (30 s, stdout 8 MiB y stderr 64 KiB por hijo, con veto de diagnósticos). La evidencia incompleta no se rellena con el sufijo, el perfil, una segunda consulta ni la afirmación del cliente. Por ejemplo, el demuxer compartido `matroska,webm` no basta para que `file.container` sea conocido; ni el vídeo sin PQ/HLG demuestra SDR, ni la falta de flags demuestra subtítulo `full`.

### Resultados de validación y explicación

Una línea JSON UTF-8 compacta con LF. Las tres consultas usan `schema_version: 1`, `command: "policy"`, `ok` booleano y **solo uno** de `result` / `error`. Comprobar también el código de salida. Son consultas distintas: aceptar `valid` únicamente en la respuesta a `validate`. Una explicación contiene `result.status` y `result.explanation`, copia exacta del DTO redactado `policy::explain` (no de `Advisory`). Los estados son terminales:

| Salida | `ok` / estado | Interpretación |
|---|---|---|
| 0 | `true` / `advisory` | Evaluación concluida sin peticiones de revisión. No implica conformidad, copia segura ni ausencia de cambios. |
| 0 | `true` / `review` | `explanation.status="advisory"` con `reviews` no vacío: hay al menos una revisión; conservar la incertidumbre. |
| 0 | `true` / `blocked` | `explanation.status="blocked"` y `blocker.code`: evidencia no vinculable, conflicto o límite del evaluador, entre otros. No hay un plan parcial. |
| 2, 3 | `false` | `usage` (incluido ID mal formado) o `input` (medio ilegible/no local). |
| 4 | `false` | `policy_read`, `policy_invalid` o `unknown_library`. Solo `policy_invalid` añade `error.diagnostic` con `code` y `location` lógica; opcionalmente `limit` o `rules` para un conflicto. |
| 5 | `false` | `media_type`, `source_changed`, `media_unavailable`, `media_failed`, `media_timeout`, `media_limit` o `media_metadata`: no hay explicación utilizable. |
| 1 | `false` si existe respuesta | Fallo interno o al escribir stdout. No se garantiza una respuesta completa. |

`explanation` incorpora `explain_version`, `policy_version`, `catalog_version` y `limits_version` (1), revisión, biblioteca, perfil, `lineage`, origen de defaults, correlación opaca `source`, `blocker`, filas y revisiones. UIDs son **cadenas** decimales; no convertirlos a índices ni a flotantes. `cost` es la reserva estimada, `limits` sus cotas; `trace_bytes` mide solo la explicación compacta (máximo 512 KiB), no la envoltura. La correlación no es un hash de contenido ni acredita que el archivo siga igual mañana. No aparecen rutas del sistema, títulos propuestos u observados, hechos crudos, textos CEL, salida de herramientas ni comandos de medios. Los IDs lógicos de configuración sí son públicos: no usarlos para almacenar secretos.

Un cliente debe limitar stdout (p. ej. 1 MiB para la envoltura completa) y tiempo total (los dos sondeos son secuenciales), no interpretar `message` ni reconstruir preferencias a partir de las filas. Protocolo/versión desconocidos, fallo de transporte y cualquier discrepancia de ID/revisión deben detener la consulta, sin decisión sustitutiva. La explicación **no es entrada de planificación ni de ejecución**. Ningún resultado, incluido `advisory`, autoriza escribir, encolar o recurrir a un planner anterior.

### Resultado de `policy plan`

La consulta calcula el estado deseado con `CompiledPolicy::plan_captures`, una pareja de observaciones del mismo FD y una sola evaluación. En Rust `plan_bound` permite reutilizar hechos vinculados, no aceptar preferencias externas. En JSON `result` es directamente el informe (`plan_version: 1`, máximo 512 KiB antes de la envoltura). Incluye `library`, `profile`, `revision`, correlación `source`, procedencia `origins`, conjuntos ordenados de motivos `reasons` y cautelas `reviews` (scope, UID decimal o null, campo y código). No contiene títulos ni secuencia objetivo, selectores, codec de destino, rutas, órdenes ni estado instalable. `capability: "unverified"` y `preservation: "retain_all_except_explicit_changes"` significan respectivamente **sin capacidad demostrada** y **obligación**, no una comprobación de salida.

| `status` | `operation` | Lectura correcta |
|---|---|---|
| `assessed` | `noop` | Sin drift observado para lo solicitado y sin revisión pendiente. |
| `assessed` o `review` | `metadata_only` | Solo títulos de audio aprobados por el evaluador; nunca provoca encode. Los otros sujetos se conservan. |
| `review` | `remux` o `transcode` | Una sola intención mínima cubre todos los cambios conocidos; retención de la salida **no probada**. |
| `review` | `null` | Hay incertidumbre y ningún cambio proponible; no es un NOOP. Una operación no nula en revisión solo describe el drift conocido. |
| `blocked` | `null` | `blocker` explica el veto terminal. Sin objetivos, operaciones ni razones parciales. |

Se mantienen los mismos errores de uso, config, transporte y lectura que en `explain`. En un conjunto de cambios manda `transcode` sobre `remux` sobre `metadata_only`, sin descartar los cambios menores del objetivo interno. Nunca se pide modificar flags, recortar idiomas, eliminar o crear pistas, recodificar audio, editar títulos de subtítulos ni tocar capítulos o adjuntos. Con secciones auxiliares observadas y cambios se marca revisión, no se presume retención de payload.

Opciones de perfil (heredables, sin efectos en el ejemplo publicado):

- `reorder_audio = false` por defecto. Solo `true` permite convertir el ranking ya resuelto en una permutación de **todos** los UIDs de audio entre sus propios huecos. Un cambio requiere orden MKV/FF concordante después de vincular UIDs, pistas ordinarias verificadas con un único default ya declarado y concordante, y ninguna revisión del evaluador. No deduce un default cuando no lo hay. Empates conservan su orden. Vídeo, subtítulos y auxiliares no son piezas de la permutación.
- `video = { kind = "preserve" }` por defecto. Una declaración explícita como `video = { kind = "encode_if_needed", codec = "hevc", skip_codecs = ["av1", "vp9"] }` sustituye la tabla completa. El target (`hevc` o `av1`) y cada codec admitido en `skip_codecs` son puntos fijos. Solo se evalúa el drift con un vídeo único y codec vinculado. Para proponer encode se exigen flags de rol completos/neutros, sin título significativo ni side-data declarada y transferencia BT.709 concordante y propiedades de pista MKV representables en este subconjunto. Metadatos de mastering, modos estéreo/alpha y propiedades desconocidas no son evidencia para proponer encode. Este subconjunto conservador **no demuestra SDR**, equivalencia de contenido, capacidad de encoder ni retención de color. Cualquier revisión del evaluador, incluida la preferencia por preservar HDR, veta el encode. No se convierte una preferencia en una política de tonemap, force o en garantía.

**Frontera:** `apsis policy plan` es consulta local. `apsis plan --profile …`, `plan_with`, `FilePlan`, el planificador de daemons y el ensayo de copia anterior no consumen este resultado ni son alternativas si falla. No se modifican los hooks, no existe `apply` y no se importan planes JSON. Para una etapa posterior habrá que demostrar por operación y por fuente qué puede preservarse; este informe no resuelve ese problema.
