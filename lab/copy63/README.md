# 6.3: ensayo privado, no comando de Apsis

No convierte un consejo en una orden. No usar en producción, en bibliotecas, en rutas de usuarios ni sobre originales. **No hay destino ni entrega de archivo:** incluso el resultado verificado desaparece al cerrar el descriptor. Un veto, fallo o resultado indeterminado termina la prueba; no escoger otra pista, añadir flags, normalizar idiomas o remultiplexar para forzar un éxito.

## Compilar solo el harness

El árbol normal conserva `MAX_TRIAL_BYTES = 16 << 20`. `manual.rs` no es un target de Cargo: ni `cargo test` ni su `--include-ignored` en el árbol normal pueden invocar estas entradas. `snapshot.py` requiere un opt-in de *build*, crea un directorio nuevo privado y cambia **una constante** a 256 MiB en esas fuentes. No hay variable de entorno, feature ni opción de tamaño. El snapshot no compila la CLI no-test, contiene solo stubs de los servicios y no debe usarse como biblioteca o paquete. El verificador, las cotas EBML, la política y los timeouts son los mismos.

Ejemplo para construir **offline** con Fenix 1.100.1, vendor ya preparado y toolchain nativa Linux x86_64 glibc 2.39. Desde el árbol integrado, `TMPDIR` privado de build (no de medios), `V` apuntando a la configuración vendor confiable:

```sh
umask 077
SNAP=$(python3 lab/copy63/snapshot.py --private-cli-test-256) || exit 1
cd "$SNAP" || exit 1
export CARGO_TARGET_DIR="$SNAP/target" CARGO_NET_OFFLINE=true
export APSIS_TEST_UTIL_LINUX_BIN=/usr/bin APSIS_TEST_MKVTOOLNIX_BIN=/usr/bin
export APSIS_TEST_COREUTILS_BIN=/usr/bin APSIS_TEST_FFMPEG_BIN=/usr/lib/jellyfin-ffmpeg
cargo --config "$V" test --locked --offline -j3 -p apsis-cli --bin apsis \
  --no-run --message-format=json > artifacts.jsonl
```

Tomar únicamente el `executable` del `compiler-artifact` con `profile.test=true` y `target.name="apsis"`. Guardarlo **privado 0700, fuera de staging**, no instalar ni distribuir. No ejecutar `cargo build` del snapshot. `/usr/bin/{mkvmerge,mkvpropedit,prlimit,sha256sum}` y `/usr/lib/jellyfin-ffmpeg/ffprobe` son rutas de compilación de este ensayo; el proceso no puede reemplazarlas mediante `PATH`. Deben ser ejecutables de confianza y soportar las opciones usadas. Para una construcción en Nix no basta copiar el ELF: revisar arquitectura, `PT_INTERP` (`/lib64/ld-linux-x86-64.so.2`), `DT_NEEDED`, ausencia de `RPATH`/`RUNPATH` de Nix y versiones GLIBC requeridas (ninguna >2.39). Probar `--list` con loader y bibliotecas de 2.39; esto **no** comprueba el kernel/procfs ni las versiones de los probes del destino. La receta offline y el control ABI exactos de esta corrida están en `build-lxc.sh` y `lxc-abi.log` de la evidencia.

## Contrato de la prueba ignorada

Solo para una fase aparte aprobada, con una **copia independiente** previamente preparada. El ensayo no abre rutas de origen: recibe stdin ya abierto `O_RDONLY`, duplica el FD y compara el inodo con `fixture.mkv` (stat sin seguir enlaces finales) en el directorio de trabajo anclado. No acepta una ruta alternativa. El coordinador debe garantizar que la copia no es un original, que no hay otro escritor, y abrir el nombre fijo sin symlinks. `nlink=1` por sí solo no demuestra procedencia. Usar montaje de staging RO/noatime si se requiere preservar también `atime` frente a lecturas del kernel. No acceder a ningún otro medio.

- Directorio nuevo propio 0700 dedicado con **exactamente** `fixture.mkv` y `selection`, ambos regulares, propios, 0600, `nlink=1`, inodos distintos. No directorios de usuarios ni enlaces. Un cambio de identidad del medio, de su entrada anclada o de `selection` invalida el resultado.
- `selection` es un registro privado de **cuatro líneas UTF-8 terminadas con LF**, máximo 256 bytes en total: SHA-256 minúsculo de la copia conocida, perfil (`movie`, `tv` o `anime`), una sola TrackUID decimal no nula sin ceros iniciales y nombre exacto de la decisión conocida por inspección RO anterior. El nombre tiene 1–128 bytes sin controles ni espacios exteriores; solo letras/números Unicode, espacio y `.()-`. No JSON, comandos, rutas, campos adicionales ni reselección. No imprimir esa inspección, el registro, la UID, el nombre o la ruta en el informe. El digest es una condición de identidad del operador, **no** sustituye la comparación por rangos.
- Ejecutar en laboratorio aislado sin red, sin credenciales, sin montajes de bibliotecas, usuario no privilegiado exclusivo, procfs y herramientas confiables; ningún otro proceso no confiable del mismo usuario. Montar `/tmp` privado, sticky de root, con cuota dedicada (p. ej. 300 MiB), soporte `O_TMPFILE|O_EXCL` y espacio libre para la copia. Root de solo lectura y un solo ensayo por presupuesto. El modo privado de Linux no protege frente al mismo UID hostil ni a root. No habilitar permisos adicionales de procfs si el entorno veta la lectura del FD privado de argumentos: el resultado es indeterminado.
- Usar límites del contenedor (p. ej. un núcleo, RAM total 1 GiB, espacio dedicado, sin swap) y watchdog de grupo. El binario comprueba los **límites duros** CPU ≤90 s, AS ≤1 GiB, FSIZE ≤256 MiB y CORE=0 antes de acceder al medio. Estos límites son por proceso; no reemplazan cgroup/cuota. Cada probe/editor conserva plazo de 30 s y capturas acotadas; copiar usa bloques de 8 KiB y plazo de 5 s; el verificador usa dos buffers de 16 KiB, sin ampliar 4096 hijos/padre. Por ensayo, un solo inodo multimedia tiene cota `min(techo, tamaño de fuente + 1 MiB)` y el registro interno de opciones uno de 16 KiB. No hay garantía de latencia con E/S bloqueada.

Las dos invocaciones son separadas y deben usar una identidad/selección vigente; la primera **no crea copia ni llama al editor**. Desde staging preparado, `TEST` absoluto al ELF privado revisado. Usar el FD de entrada suministrado por el coordinador; más abajo se supone ya en stdin (volver a suministrarlo en la segunda ejecución). No pasar rutas, metadata ni más argumentos. No correr sobre medios reales durante la fase sintética.

```sh
/usr/bin/env -i PATH=/usr/bin LC_ALL=C.UTF-8 /usr/bin/timeout -k 2 120 \
  /usr/bin/prlimit --core=0:0 --cpu=90:90 --as=1073741824:1073741824 \
  --fsize=268435456:268435456 -- "$TEST" --ignored --exact \
  media::copy_trial::manual::admissibility --test-threads=1
# Solo tras admisión y autorización separada para editar la copia anónima:
/usr/bin/env -i PATH=/usr/bin LC_ALL=C.UTF-8 /usr/bin/timeout -k 2 120 \
  /usr/bin/prlimit --core=0:0 --cpu=90:90 --as=1073741824:1073741824 \
  --fsize=268435456:268435456 -- "$TEST" --ignored --exact \
  media::copy_trial::manual::anonymous_trial --test-threads=1
```

Exigir el nombre exacto, estado 0 y **una** prueba aprobada; cero pruebas no es admisión. `veto` indica selección no autorizada; `indeterminate`, timeout, señal o error de herramienta no prueban nada. No persistir los pipes ni trazas con datos. Ni la admisión ni una copia verificada autorizan publicación, recuperación de un archivo reemplazado, cambios de idiomas/flags, remux o ejecución en servicios.
