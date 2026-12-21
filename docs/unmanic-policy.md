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

**Qué cambia con la observación nativa.** Tras la pareja de herramientas y antes de evaluar, `plan` y `explain` leen los `TrackEntry` por posición en **ese mismo descriptor**, y vuelven a verificar la identidad del descriptor y de ambas rutas. Exigen igualdad del conjunto de `TrackUID`, clase y `TrackNumber` publicado por MKVToolNix. La asociación con FFmpeg sigue siendo la única no disputada del inventario; ni el orden, ni el ID de mkvmerge, ni el índice global de FFmpeg son el número de pista. No hay un tercer proceso, segunda evaluación ni vuelta al modo basado en capturas. `inspect --media-v1` conserva su interpretación histórica; no es una llamada interna de política.

- Que el valor *efectivo* sea inglés (campo `Language` omitido o elemento de longitud cero) no es evidencia de una **declaración** inglesa, aunque ambas herramientas publiquen `eng`. La precedencia de `LanguageBCP47` tampoco justifica usar el campo perdedor si el preferido es ilegible. Un `es`/`spa` explícito y corroborado puede participar como idioma genérico en predicados, ranking y cobertura, con revisión de región: no aporta un rótulo regional ni habilita un cambio de nombre.
- Nombre, flags y declaraciones se contrastan con sus herramientas vinculadas. Un título `CC` y `disposition.captions` son indicios protegidos; no son un bit físico de *closed captions*, ni SDH ni declaración de subtítulo ordinario. La ausencia de bits protectores sin default no es `false`. Las reglas, los perfiles y el vocabulario de roles no cambian: con evidencia insuficiente se abstienen. Un nombre físico significativo no corroborado bloquea el lote para no perder un nombre existente al comprobar colisiones.
- El lector admite un subconjunto **finito**, de un solo enlace duro; no recorre los payloads para certificar su integridad. Layout no admitido o fuente con varios enlaces: `media_metadata`; límite del lector: `media_limit`; identidad cambiada: `source_changed`. Un inventario bloqueado sigue bloqueado (`inventory`), UID/clase/número no vinculables dan `incomplete_join` y una contradicción en la proyección da `invalid_projection`. No se emiten hechos parciales ni nuevas autorizaciones. Una comprobación de stat no es una instantánea transaccional.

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

La consulta calcula el estado deseado con `CompiledPolicy::plan_observation` y una sola evaluación de hechos vinculados. En Rust `plan_bound` permite reutilizar esos hechos, no aceptar preferencias externas. `plan_captures`/`evaluate_captures` conservan la semántica de la API de dos capturas (incluidas las fixtures simuladas); no acreditan presencia física ni equivalencia con el resultado nativo. En JSON `result` es directamente el informe (`plan_version: 1`, máximo 512 KiB antes de la envoltura). Incluye `library`, `profile`, `revision`, correlación `source`, procedencia `origins`, conjuntos ordenados de motivos `reasons` y cautelas `reviews` (scope, UID decimal o null, campo y código). No contiene títulos ni secuencia objetivo, selectores, codec de destino, rutas, órdenes ni estado instalable. `capability: "unverified"` y `preservation: "retain_all_except_explicit_changes"` significan respectivamente **sin capacidad demostrada** y **obligación**, no una comprobación de salida.

| `status` | `operation` | Lectura correcta |
|---|---|---|
| `assessed` | `noop` | Sin drift observado para lo solicitado y sin revisión pendiente. |
| `assessed` o `review` | `metadata_only` | Títulos de audio y, solo con el opt-in local descrito abajo, una pareja de idioma corroborada. Nunca provoca encode. Los otros sujetos se conservan. |
| `review` | `remux` o `transcode` | Una sola intención mínima cubre todos los cambios conocidos; retención de la salida **no probada**. |
| `review` | `null` | Hay incertidumbre y ningún cambio proponible; no es un NOOP. Una operación no nula en revisión solo describe el drift conocido. |
| `blocked` | `null` | `blocker` explica el veto terminal. Sin objetivos, operaciones ni razones parciales. |

Se mantienen los mismos errores de uso, config, transporte y lectura que en `explain`. En un conjunto de cambios manda `transcode` sobre `remux` sobre `metadata_only`, sin descartar los cambios menores del objetivo interno. Nunca se pide modificar flags, recortar idiomas, eliminar o crear pistas, recodificar audio, editar títulos de subtítulos ni tocar capítulos o adjuntos. Con secciones auxiliares observadas y cambios se marca revisión, no se presume retención de payload.

Opciones de perfil (heredables, sin efectos en el ejemplo publicado):

- `reorder_audio = false` por defecto. Solo `true` permite convertir el ranking ya resuelto en una permutación de **todos** los UIDs de audio entre sus propios huecos. Un cambio requiere orden MKV/FF concordante después de vincular UIDs, pistas ordinarias verificadas con un único default ya declarado y concordante, y ninguna revisión del evaluador. No deduce un default cuando no lo hay. Empates conservan su orden. Vídeo, subtítulos y auxiliares no son piezas de la permutación.
- `video = { kind = "preserve" }` por defecto. Una declaración explícita como `video = { kind = "encode_if_needed", codec = "hevc", skip_codecs = ["av1", "vp9"] }` sustituye la tabla completa. El target (`hevc` o `av1`) y cada codec admitido en `skip_codecs` son puntos fijos. Solo se evalúa el drift con un vídeo único y codec vinculado. Para proponer encode se exigen flags de rol completos/neutros, sin título significativo ni side-data declarada y transferencia BT.709 concordante y propiedades de pista MKV representables en este subconjunto. Metadatos de mastering, modos estéreo/alpha y propiedades desconocidas no son evidencia para proponer encode. Este subconjunto conservador **no demuestra SDR**, equivalencia de contenido, capacidad de encoder ni retención de color. Cualquier revisión del evaluador, incluida la preferencia por preservar HDR, veta el encode. No se convierte una preferencia en una política de tonemap, force o en garantía.

**Excepción no heredable:** `normalize_audio_metadata = true` en el perfil seleccionado solicita evaluar conjuntamente la pareja de idioma y el título de audio. Omitir la clave o fijarla a `false` lo desactiva, aunque un padre la habilite. No se modifica ningún perfil del ejemplo. Cambiar los bytes del TOML cambia la revisión; el informe JSON v1 conserva sus campos y no incluye ni valores objetivo ni permisos. Las dos API de capturas sin observación física bloquean este perfil: no hay ruta alternativa.

La primera comparación requiere un solo audio ordinario en el archivo, las cuatro protecciones físicas explícitamente a cero, `FlagOriginal` omitido y un título ausente o técnico corroborado que la política ya propone cambiar. Su `Language` debe ser literalmente el ISO bibliográfico sustentado por los dos sondeos; `LanguageBCP47` debe faltar físicamente. Por ejemplo, con `jpn` y sin BCP47, el objetivo completo es `(jpn, ja)` más el nombre de política: solo faltan `ja` y el nombre; `jpn` se conserva como condición de igualdad, nunca se pide reescribirlo. No se inventa una región ni se limpia padding, un elemento vacío o un nombre significativo. Una consulta nueva con pareja y título ya satisfechos puede dar `noop`; no permite reutilizar la confirmación anterior. Estados intermedios que necesitarían editar solo el nombre o solo el idioma quedan fuera de esta primera demostración.

El orden completo de retención debe coincidir entre la secuencia física de `TrackEntry`, el orden MKV y los índices globales crecientes de FF; las tres secuencias se cotejan **después** del binding, nunca se atribuye una identidad por posición. Esto incluye los vídeos aun cuando solo haya un audio. Para declarar `noop` en este perfil, el título físico corroborado debe coincidir literalmente con el objetivo. Por ejemplo, `Café` en NFC y su equivalente NFD reservan el mismo nombre, pero no son los mismos bytes: se revisa sin reescribir ni declarar cumplido el objetivo.

Antes de ofrecer la comparación conjunta, el motor sustituye solo el nombre y el BCP47 propuestos **en memoria** (entrada física y observaciones de las herramientas). Vuelve a vincular y a evaluar la misma política sobre ese estado hipotético: debe resultar `assessed/noop`, con el mismo origen y orden. Las guardias, predicados, reserva de nombres y clasificador de indicios son los mismos. Así, una plantilla con espacio final o una etiqueta que introduzca comentario, negación, idioma o región incompatibles no entrega ni el delta ni el nombre alternativo. Hay como máximo un segundo pase, con el presupuesto CEL restante. Este filtro no predice cómo serializa un editor, no es una observación real del resultado y no sustituiría una relectura independiente.

Una comparación requiere coincidencia de fuente, revisión, biblioteca, orden de retención, UID y todos los valores. Cualquier revisión del archivo, colisión, otra pista de audio, subtítulo, intención mixta o evidencia incompleta impide el resultado conjunto; nunca se elige un subconjunto. Los subtítulos necesitan su propia prueba de preservación del rol, no basta `forced=false`. No hay cambios en D1 ni un nuevo escritor: esta comparación no comprueba una copia ni permite producirla.

**Frontera:** `apsis policy plan` es consulta local. `apsis plan --profile …`, `plan_with`, `FilePlan`, el planificador de daemons y el ensayo de copia anterior no consumen este resultado ni son alternativas si falla. No se modifican los hooks instalados, no existe `apply` y no se importan planes JSON. Para una etapa posterior habrá que demostrar por operación y por fuente qué puede preservarse; este informe no resuelve ese problema.

### Simulación privada de los dos hooks (Linux, sin instalar)

[`PolicyLab`](../integrations/unmanic/policy_lab.py) es una entrada separada para un **doble de host**, no un modo del plugin instalado. No importa `plugin.py`, Pyflows ni un planificador Python. No usa YAML ni descubre configuración. En un proceso de laboratorio con el árbol en `sys.path`, la configuración explícita tiene esta forma:

```python
from integrations.unmanic.policy_lab import PolicyLab

lab = PolicyLab({
    "mode": "dry_run",
    "binary": "/tools/apsis",
    "config": "/src/examples/unmanic/apsis.toml",
    "revision": "ee2492b8355920e8934c8bdbd16de86c5901b085957c496368d894af9e9a6e2b",
    "libraries": [{"root": "/tmp/private-fixtures", "id": "movies"}],
})
source = "/tmp/private-fixtures/synthetic.mkv"
lab.on_library_management_file_test({"path": source})
lab.on_worker_process({"original_file_path": source, "file_in": source})
```

La revisión anterior corresponde **solo a los bytes del ejemplo**. Fijarla de antemano; no aprenderla de la respuesta ni refrescarla en caso de discrepancia. Las rutas deben ser absolutas y canónicas, sin enlaces simbólicos. La raíz seleccionada debe ser privada (p. ej. `0700`), del usuario del simulador, y contener una fixture regular de ese usuario sin otros enlaces duros. Las asociaciones deben tener raíces disjuntas; el ejecutable y el TOML han de quedar fuera de todas ellas. El doble fija una copia inmutable de esta configuración al construirse. La biblioteca nunca se deduce de nombres, sufijos, entradas temporales ni `file_out`. El worker exige **ambos** campos y la misma ruta; incluso una copia byte a byte es otra entrada. Cada hook apto realiza su propia consulta una vez, con origen fijado y cotejo antes/después; el token de stat se compara sin guardarlo ni convertirlo en permiso. No hay promesa de vigencia entre hooks.

Ejecutar únicamente en un namespace privado Linux con procfs, sin red ni GPU, checkout/herramientas confiables de solo lectura y `/tmp` efímero. `binary` debe ser el ejecutable confiable; `mkvmerge` y `ffprobe` deben estar disponibles en el **PATH mínimo del hijo** (`os.defpath`), no mediante variables heredadas. No colocar un intérprete, un wrapper suministrado por la biblioteca ni un binario ajeno en `binary`. La privacidad y el origen sintético de los medios son condiciones del laboratorio; los permisos de un directorio no prueban su contenido. `APSIS_TEST_CLI=/tools/apsis python3 -B -m pytest -q -p no:cacheprovider --confcutdir=integrations/unmanic integrations/unmanic/tests/test_policy_lab.py` comprueba ambos dobles y crea su propio MKV efímero para consultar los cinco perfiles. No ejecutar contra una biblioteca real.

Solo se informa por el logger del módulo: hook, estado, operación consultiva y números de motivos y revisiones. Un `review` conserva el veto incluso con operación, `blocked` y `abstained` no son `noop`. El adaptador devuelve el mismo objeto del host sin modificarlo: ni agrega ni limpia `exec_command`, `repeat`, `file_move`, destinos o claves de cola, y no produce sidecars. No procesa ni publica salidas. Esto **no protege** de la ejecución que pudiera iniciar otro plugin. No instalar ni conectar este doble a Unmanic, a un broker o a un ejecutor; no se ha probado ese escenario.

### Artefacto local con entrada de plugin

Para probar la **carga por archivo**, y no solo la clase anterior, [`lab_entry/assemble.py`](../integrations/unmanic/lab_entry/assemble.py) construye un directorio con ID `apsis_policy_plan_lab`, distinto de `pyflows_transcode`. Su `info.json` anuncia los dos hooks; su `plugin.py` exporta `on_library_management_file_test(data)` y `on_worker_process(data)` como funciones de módulo. Las dos delegan en **una misma** `PolicyLab`, construida al importar el módulo. No se toca el `plugin.py` instalado. El runtime privado se carga por su ubicación dentro del artefacto, no por una búsqueda de `_engine`, Pyflows o paquetes del host.

El ensamblado contiene **seis archivos**: los dos de entrada, `policy_lab.py` usado byte por byte como `__init__.py` privado, el validador del informe, el transporte y su único supervisor. No incorpora TOML activo, ejecutable, planificador, motor multimedia, SDK, instalador ni herramienta de transferencia. Crea un temporal privado nuevo en `/tmp`, sin aceptar destino; sale y lo retira. Dos construcciones reproducen los mismos nombres, permisos y bytes, no el mismo inode ni los tiempos del sistema de archivos. Para mostrar su manifiesto de hashes dentro del laboratorio:

```sh
python3 -ISB integrations/unmanic/lab_entry/assemble.py
```

**Opt-in de la fixture:** solo el host simulado puede añadir, antes de la carga y en ese temporal, `lab-settings.toml` privado (fichero regular del usuario, sin enlaces, máx. 16 KiB, p. ej. `0600`). Solo se admite el layout temporal del ensamblador (`/tmp/apsis-entry-…/apsis_policy_plan_lab`, ambos directorios privados del usuario), no una ubicación ordinaria de plugins. El archivo no se busca en el entorno ni en el directorio de trabajo. El esquema mínimo es el siguiente; **estos valores son marcadores, no una configuración válida**:

```toml
mode = "dry_run"
binary = "/LAB-BIN/apsis"
config = "/LAB-CONFIG/policy.toml"
revision = "<revision fijada de 64 hex>"
[[libraries]]
root = "/LAB-PRIVATE/fixtures"
id = "movies"
```

Ausencia, lectura insegura, TOML duplicado, revisión mal formada, modo distinto o clave extra: el módulo queda inerte durante toda la carga; ambos hooks se abstienen, sin recuperar la última configuración ni elegir otra entrada. Una revisión válida pero discrepante en el informe también veta la observación. En caso de runtime incompleto no se busca ninguna implementación alternativa.

**Prueba reproducible:** en el mismo sandbox CPU de la sección anterior (Linux, Python ≥3.11, `/tools/apsis` de confianza, `ffmpeg` para crear la fixture y los dos lectores en el PATH mínimo), ejecutar `APSIS_TEST_CLI=/tools/apsis python3 -B -m pytest -q -p no:cacheprovider --confcutdir=integrations/unmanic integrations/unmanic/tests/test_policy_lab_entry.py`. El host de prueba es un intérprete nuevo `-ISB` con entorno explícito: lee `info.json`, importa `plugin.py` con `spec_from_file_location` y llama por nombre a ambas funciones. Ni el checkout ni el artefacto están en `sys.path`, y no se requieren módulos de Unmanic. Con una fixture MKV sintética y el TOML publicado se comprueba que cada callback apto consulta la CLI una vez y que datos de host, fixture y artefacto no cambian. Sin opt-in no hay procesos de consulta.

Esto **no verifica el cargador real**: ni descubrimiento/instalación de plugins, validación de manifiestos por una versión de Unmanic, UI, recarga, orden o concurrencia de hooks, procesamiento de la cola, sustitución de salidas o publicación. La declaración de compatibilidad del manifiesto reproduce la forma de la fixture, no certifica compatibilidad con ninguna instalación. No se inició Unmanic ni se activó una integración real.
