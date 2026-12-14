# ⬢ Basalt

<img src="assets/basalt-128.png" width="88" alt="Logo de Basalt">

**Cliente de bases de datos TUI para terminal.** Un solo binario, sin Electron, sin
WebView, sin navegador. Funciona por SSH en cualquier servidor Linux.

![Pantalla de conexiones](docs/connections.png)

Basalt arranca en milisegundos, consume unos pocos MB de RAM y detecta
automáticamente las bases de datos que tengas levantadas en Docker, incluidas
sus credenciales.

## Funciones

- **Conexiones guardadas** en `~/.config/basalt/config.toml`.
- **Docker en vivo**: al abrir la pantalla de conexiones consulta `docker ps` e
  inspecciona los contenedores en marcha. Detecta PostgreSQL/PostGIS/pgvector/
  Timescale/Cockroach y MySQL/MariaDB, lee sus variables de entorno
  (`POSTGRES_USER`, `POSTGRES_PASSWORD`, `MYSQL_DATABASE`, …), publica el puerto
  real del host y construye la URL de conexión por ti.
- **Explorador de tablas**: lista todas las tablas y vistas con sus columnas,
  tipos y claves primarias; `Enter` carga sus datos sin escribir SQL e `i`
  inserta el nombre en el editor.
- **Autocompletado**: sugerencias de tablas, columnas y palabras clave SQL
  mientras escribes (`Ctrl+Espacio`), con navegación por flechas y `Tab`.
- **Editor SQL** multilínea con resaltado básico, números de línea y scroll
  horizontal.
- **Archivos `.sql`**: ábrelos con doble clic desde el escritorio (asociación
  MIME incluida) o con `basalt archivo.sql`. `F4` abre un archivo y `Ctrl+S` lo
  guarda; el nombre aparece en el título del editor y de la terminal.
- **Ejecución de scripts**: `F5` ejecuta la sentencia bajo el cursor y
  `Ctrl+Enter` ejecuta todo el archivo en orden. El divisor entiende cadenas,
  comentarios, identificadores entrecomillados y bloques `$$` de PostgreSQL.
- **Resultados** en tabla con scroll vertical y horizontal, alineación numérica,
  `NULL` diferenciado y pie con tiempo y número de filas.
- **Historial** local en SQLite (últimas 500 consultas), navegable y reutilizable.
- **Cancelación** de consultas en curso con `Esc`.
- **Modo seguro**: `DROP`, `TRUNCATE`, `ALTER` y `DELETE`/`UPDATE` sin `WHERE`
  piden confirmación.
- **Modo no interactivo** para scripts: `basalt -c "<SQL>"` con salida en tabla,
  CSV o JSON.
- SQLite, PostgreSQL y MySQL/MariaDB con `rustls` (sin OpenSSL, fácil de empaquetar
  estático).

![Explorador de tablas y resultados](docs/query.png)

El autocompletado conoce las tablas, sus columnas y las palabras clave de SQL:

![Autocompletado](docs/autocomplete.png)

Un archivo `.sql` abierto con doble clic, con la sentencia bajo el cursor ejecutada:

![Archivo SQL y ejecución](docs/file.png)

## Instalación

La forma recomendada instala el binario, los iconos, el lanzador del menú y la
asociación de archivos `.sql`:

```bash
./install.sh
```

Después puedes abrir Basalt desde el menú de aplicaciones o haciendo doble clic
en cualquier archivo `.sql`.

Instalación manual mínima:

```bash
cargo build --release
install -m755 target/release/basalt ~/.local/bin/basalt
```

Requisitos: Rust estable. Para el panel de Docker, el usuario debe poder hablar
con el socket de Docker:

```bash
sudo usermod -aG docker "$USER"
# cierra sesión y vuelve a entrar, o ejecuta: newgrp docker
```

## Uso

```bash
basalt                                     # interfaz interactiva
basalt archivo.sql                         # abre un archivo en el editor
basalt --docker                            # lista contenedores de BD en marcha
basalt -c "select 1" --conn "mi-postgres"  # consulta con una conexión guardada
basalt -c "select * from users" --url "sqlite:///tmp/demo.db" --format csv
```

Al abrir un archivo, Basalt se conecta automáticamente a la última conexión
usada para que puedas ejecutarlo enseguida.

### Atajos

Pantalla de conexiones:

| Tecla | Acción |
| --- | --- |
| `Tab` | cambiar entre conexiones guardadas y Docker |
| `↑` `↓` / `j` `k` | moverse |
| `Enter` | conectar a la selección |
| `a` / `e` / `d` | añadir / editar / borrar conexión |
| `s` | guardar un contenedor Docker como conexión |
| `r` | redetectar contenedores |
| `q` / `Ctrl+C` | salir |

Espacio de trabajo:

| Tecla | Acción |
| --- | --- |
| `Tab` / `Shift+Tab` | tablas → editor → resultados → historial |
| `F5` | ejecutar la sentencia bajo el cursor |
| `Ctrl+Enter` / `Alt+Enter` / `Ctrl+R` | ejecutar todo el script en orden |
| `F4` | abrir un archivo `.sql` |
| `Ctrl+S` | guardar el archivo actual (si no hay, pide la ruta) |
| `Esc` | cerrar sugerencias, cancelar la consulta en curso o volver a conexiones |
| `Ctrl+O` / `F2` | volver a conexiones |
| `F3` / `Ctrl+H` | enfocar el historial (`Enter` carga la consulta) |
| `Ctrl+Espacio` | abrir el autocompletado |
| `↑` `↓` + `Tab`/`Enter` | elegir y aceptar una sugerencia |
| `Ctrl+←` / `Ctrl+→` | palabra anterior / siguiente |
| `Ctrl+L` | vaciar el editor |
| `F1` / `?` | ayuda y repaso de SQL básico |
| `Ctrl+C` | salir |

Explorador de tablas (pulsa `Shift+Tab` desde el editor o `Tab` hasta él):

| Tecla | Acción |
| --- | --- |
| `↑` `↓` / `j` `k` | elegir tabla (las columnas se actualizan al momento) |
| `Enter` | mostrar sus datos en la tabla de resultados |
| `i` | insertar el nombre cualificado de la tabla en el editor |
| `r` | recargar tablas, columnas y autocompletado |

## Configuración

`~/.config/basalt/config.toml` (se crea solo, permisos `0600`):

```toml
max_rows = 5000
safe_mode = true

[[connections]]
name = "local"
url = "sqlite:///home/yo/datos.db"

[[connections]]
name = "produccion"
url = "postgres://app@db.interna:5432/app"
password_env = "PGPASSWORD"   # la contraseña se lee del entorno, no del fichero
```

La URL usa el formato de SQLx:

- `sqlite:///ruta/absoluta.db` o `sqlite:relativa.db`
- `postgres://usuario:password@host:5432/base`
- `mysql://usuario:password@host:3306/base`

Si la URL no lleva contraseña y `password_env` apunta a una variable definida,
Basalt la inyecta al conectar. Las conexiones creadas desde Docker incluyen la
contraseña detectada en el contenedor; el fichero queda legible solo por tu
usuario.

El historial se guarda en `~/.local/share/basalt/basalt.db`.

## Cómo funciona

- [`ratatui`](https://crates.io/crates/ratatui) + `crossterm` para la interfaz.
- [`sqlx`](https://crates.io/crates/sqlx) con pools tipados por motor (sin macros
  de compilación: el SQL lo escribe el usuario en tiempo de ejecución).
- `tokio` para consultas en segundo plano; la TUI nunca se bloquea.
- SQLite local (también con sqlx) para historial y configuración de sesión.
- El panel Docker ejecuta `docker ps` + `docker inspect` en un hilo aparte.

### Límites actuales

- `F5` ejecuta una sentencia (la del cursor); `Ctrl+Enter` ejecuta el archivo
  completo en orden y muestra el resultado de la última sentencia. Si una falla,
  se detiene e indica cuál.
- Se traen como máximo `max_rows` filas (5000 por defecto); el resto se indica
  como «limitado a N».
- Sin edición de celdas ni túneles SSH (usa `ssh -L` para túneles).
- El explorador muestra todos los esquemas de PostgreSQL y la base actual de
  MySQL/MariaDB; no hay filtro de tablas todavía.
- SQLite y PostgreSQL están validados contra servidores reales. MySQL/MariaDB
  usa el driver nativo de SQLx pero aún no se ha probado contra un servidor.

## Desarrollo

```bash
cargo test
cargo clippy
cargo build --release
```

## Licencia

MIT.
