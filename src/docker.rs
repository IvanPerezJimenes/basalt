use std::collections::HashMap;
use std::process::Command;

use serde_json::Value as Json;

/// Databases discovered inside running Docker containers.
#[derive(Clone, Debug)]
pub struct DockerDb {
    pub container: String,
    pub engine: String,
    pub supported: bool,
    pub url: Option<String>,
    pub host_port: Option<u16>,
    pub note: String,
}

enum Kind {
    Postgres,
    MySql,
    Unsupported(&'static str),
}

fn detect_kind(image: &str) -> Option<Kind> {
    let repo = image
        .rsplit('/')
        .next()
        .unwrap_or(image)
        .split(':')
        .next()
        .unwrap_or(image)
        .to_ascii_lowercase();

    let has = |needle: &str| repo.contains(needle);

    if has("postgres") || has("postgis") || has("pgvector") || has("timescale") || has("cockroach")
    {
        return Some(Kind::Postgres);
    }
    if has("mysql") || has("mariadb") || has("percona") {
        return Some(Kind::MySql);
    }
    if has("mongo") {
        return Some(Kind::Unsupported("MongoDB (no es SQL)"));
    }
    if has("redis") || has("valkey") {
        return Some(Kind::Unsupported("Redis (no es SQL)"));
    }
    if has("mssql") || has("sqlserver") {
        return Some(Kind::Unsupported("SQL Server (driver aún no incluido)"));
    }
    if has("clickhouse") {
        return Some(Kind::Unsupported("ClickHouse (aún no soportado)"));
    }
    if has("cassandra") || has("scylla") {
        return Some(Kind::Unsupported("Cassandra (no es SQL)"));
    }
    if has("neo4j") {
        return Some(Kind::Unsupported("Neo4j (no es SQL)"));
    }
    if has("influxdb") {
        return Some(Kind::Unsupported("InfluxDB (no es SQL)"));
    }
    if has("oracle") {
        return Some(Kind::Unsupported("Oracle (aún no soportado)"));
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GroupState {
    Active,
    MemberInactive,
    NotMember,
}

fn self_gids() -> Vec<u32> {
    let mut gids = Vec::new();
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("Groups:") {
                gids.extend(
                    rest.split_whitespace()
                        .filter_map(|g| g.parse::<u32>().ok()),
                );
            }
        }
    }
    gids
}

fn docker_group_state() -> GroupState {
    let content = match std::fs::read_to_string("/etc/group") {
        Ok(text) => text,
        Err(_) => return GroupState::NotMember,
    };
    let line = content.lines().find(|l| l.split(':').next() == Some("docker"));
    let Some(line) = line else {
        return GroupState::NotMember;
    };
    let fields: Vec<&str> = line.split(':').collect();
    let gid: u32 = fields.get(2).and_then(|g| g.parse().ok()).unwrap_or(0);
    if self_gids().contains(&gid) {
        return GroupState::Active;
    }
    let members: Vec<&str> = fields
        .get(3)
        .map(|m| m.split(',').filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    let user = std::env::var("USER").unwrap_or_default();
    if !user.is_empty() && members.contains(&user.as_str()) {
        GroupState::MemberInactive
    } else {
        GroupState::NotMember
    }
}

fn explain_docker_error(stderr: &str) -> String {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("permission denied") {
        match docker_group_state() {
            GroupState::MemberInactive => "Tu usuario ya está en el grupo docker, pero esta \
                 terminal se abrió antes del cambio, así que el grupo aún no está activo.\n\
                 Ejecuta esto en la misma terminal:\n\
                 \n\
                 newgrp docker -c basalt\n\
                 \n\
                 o abre una sesión nueva (cerrar sesión y volver a entrar)."
                .to_string(),
            GroupState::Active => "Sin permiso para usar Docker aunque el grupo docker está \
                 activo: revisa los permisos del socket (`ls -l /var/run/docker.sock`)."
                .to_string(),
            GroupState::NotMember => {
                "Sin permiso para usar Docker. Añade tu usuario al grupo docker:\n\
                 sudo usermod -aG docker $USER\n\
                 y vuelve a iniciar sesión (o ejecuta `newgrp docker`)."
                    .to_string()
            }
        }
    } else if lower.contains("cannot connect to the docker daemon")
        || lower.contains("is the docker daemon running")
    {
        "El daemon de Docker no está en marcha.".to_string()
    } else {
        let msg = stderr.trim();
        if msg.is_empty() {
            "docker falló sin mensaje de error".to_string()
        } else {
            msg.to_string()
        }
    }
}

pub fn detect() -> Result<Vec<DockerDb>, String> {
    let ps = Command::new("docker")
        .args(["ps", "-q", "--no-trunc"])
        .output();

    let ps = match ps {
        Ok(o) => o,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err("Docker no está instalado o no está en PATH.".to_string())
        }
        Err(err) => return Err(format!("no se pudo ejecutar docker: {err}")),
    };

    if !ps.status.success() {
        return Err(explain_docker_error(&String::from_utf8_lossy(&ps.stderr)));
    }

    let stdout = String::from_utf8_lossy(&ps.stdout);
    let ids: Vec<&str> = stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }

    let inspect = Command::new("docker")
        .arg("inspect")
        .args(&ids)
        .output()
        .map_err(|err| format!("no se pudo ejecutar docker inspect: {err}"))?;
    if !inspect.status.success() {
        return Err(explain_docker_error(&String::from_utf8_lossy(&inspect.stderr)));
    }

    let json: Json = serde_json::from_slice(&inspect.stdout)
        .map_err(|err| format!("respuesta de docker inspect ilegible: {err}"))?;
    let containers = json
        .as_array()
        .ok_or_else(|| "respuesta de docker inspect inesperada".to_string())?;

    let mut out = Vec::new();
    for c in containers {
        if let Some(db) = parse_container(c) {
            out.push(db);
        }
    }
    out.sort_by(|a, b| a.container.to_lowercase().cmp(&b.container.to_lowercase()));
    Ok(out)
}

fn parse_container(c: &Json) -> Option<DockerDb> {
    let container = c["Name"].as_str()?.trim_start_matches('/').to_string();
    let image_full = c["Config"]["Image"].as_str().unwrap_or("").to_string();
    let kind = detect_kind(&image_full)?;

    let env: HashMap<String, String> = c["Config"]["Env"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str())
                .filter_map(|kv| kv.split_once('='))
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        })
        .unwrap_or_default();

    let env_get = |keys: &[&str]| -> Option<String> {
        keys.iter()
            .filter_map(|k| env.get(*k))
            .find(|v| !v.is_empty())
            .cloned()
    };

    let (engine, scheme, container_port, user, pass, dbname) = match kind {
        Kind::Postgres => {
            let user = env_get(&["POSTGRES_USER", "PGUSER"]).unwrap_or_else(|| "postgres".into());
            let pass = env_get(&["POSTGRES_PASSWORD", "PGPASSWORD"]);
            let db = env_get(&["POSTGRES_DB", "PGDATABASE"]).unwrap_or_else(|| user.clone());
            ("PostgreSQL", "postgres", 5432u16, user, pass, db)
        }
        Kind::MySql => {
            let pass = env_get(&[
                "MYSQL_PASSWORD",
                "MARIADB_PASSWORD",
                "MYSQL_ROOT_PASSWORD",
                "MARIADB_ROOT_PASSWORD",
            ]);
            let user = env_get(&["MYSQL_USER", "MARIADB_USER"]).unwrap_or_else(|| "root".into());
            let db = env_get(&["MYSQL_DATABASE", "MARIADB_DATABASE"]).unwrap_or_default();
            ("MySQL/MariaDB", "mysql", 3306u16, user, pass, db)
        }
        Kind::Unsupported(reason) => {
            return Some(DockerDb {
                container,
                engine: reason.to_string(),
                supported: false,
                url: None,
                host_port: None,
                note: "no soportado todavía".to_string(),
            })
        }
    };

    let (host, host_port) = match published_port(&c["NetworkSettings"]["Ports"], container_port) {
        Some(v) => v,
        None => {
            return Some(DockerDb {
                container,
                engine: engine.to_string(),
                supported: false,
                url: None,
                host_port: None,
                note: "sin puerto publicado (usa docker run -p)".to_string(),
            })
        }
    };

    let url = build_url(scheme, &user, pass.as_deref(), &host, host_port, &dbname);
    let note = if pass.is_some() {
        format!("{user}@{dbname}")
    } else {
        format!("{user}@{} (sin contraseña detectada)", if dbname.is_empty() { "?" } else { &dbname })
    };

    Some(DockerDb {
        container,
        engine: engine.to_string(),
        supported: url.is_some(),
        url,
        host_port: Some(host_port),
        note,
    })
}

fn published_port(ports: &Json, container_port: u16) -> Option<(String, u16)> {
    let map = ports.as_object()?;

    let mut keys: Vec<&String> = map
        .keys()
        .filter(|k| k.ends_with("/tcp"))
        .collect();
    // Prefer the engine's canonical port, then any published TCP port.
    keys.sort_by_key(|k| {
        let port = k
            .split('/')
            .next()
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(0);
        (port != container_port, port)
    });

    for key in keys {
        let bindings = match map.get(key).and_then(|v| v.as_array()) {
            Some(b) if !b.is_empty() => b,
            _ => continue,
        };
        let preferred = bindings
            .iter()
            .find(|b| {
                b["HostIp"]
                    .as_str()
                    .map(|ip| ip == "0.0.0.0" || ip == "127.0.0.1")
                    .unwrap_or(false)
            })
            .or_else(|| bindings.first())?;

        if let Some(port) = preferred["HostPort"]
            .as_str()
            .and_then(|p| p.parse::<u16>().ok())
        {
            let ip = preferred["HostIp"].as_str().unwrap_or("127.0.0.1");
            let host = if ip.is_empty() || ip == "0.0.0.0" || ip == "::" {
                "127.0.0.1".to_string()
            } else {
                ip.to_string()
            };
            return Some((host, port));
        }
    }
    None
}

fn build_url(
    scheme: &str,
    user: &str,
    password: Option<&str>,
    host: &str,
    port: u16,
    dbname: &str,
) -> Option<String> {
    let mut url = url::Url::parse(&format!("{scheme}://localhost/")).ok()?;
    if !user.is_empty() {
        url.set_username(user).ok()?;
    }
    if let Some(pass) = password {
        if !pass.is_empty() {
            url.set_password(Some(pass)).ok()?;
        }
    }
    url.set_host(Some(host)).ok()?;
    url.set_port(Some(port)).ok()?;
    if dbname.is_empty() {
        url.set_path("");
    } else {
        url.set_path(&format!("/{dbname}"));
    }
    Some(url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inspect(json: &str) -> DockerDb {
        let value: Json = serde_json::from_str(json).unwrap();
        parse_container(&value).unwrap()
    }

    #[test]
    fn detects_known_engines() {
        assert!(matches!(detect_kind("postgres:16"), Some(Kind::Postgres)));
        assert!(matches!(detect_kind("postgis/postgis:15"), Some(Kind::Postgres)));
        assert!(matches!(detect_kind("docker.io/library/mariadb:11"), Some(Kind::MySql)));
        assert!(matches!(detect_kind("redis:7"), Some(Kind::Unsupported(_))));
        assert!(detect_kind("nginx:latest").is_none());
    }

    #[test]
    fn builds_postgres_url_from_container_env() {
        let db = inspect(
            r#"{
                "Name": "/pg-local",
                "Config": {
                    "Image": "postgres:16",
                    "Env": ["POSTGRES_USER=app", "POSTGRES_PASSWORD=s3cr3t", "POSTGRES_DB=appdb"]
                },
                "NetworkSettings": {
                    "Ports": {"5432/tcp": [{"HostIp": "0.0.0.0", "HostPort": "55432"}]}
                }
            }"#,
        );
        assert!(db.supported);
        assert_eq!(db.host_port, Some(55432));
        let url = db.url.unwrap();
        assert!(url.starts_with("postgres://app:"), "{url}");
        assert!(url.contains("127.0.0.1:55432/appdb"), "{url}");
    }

    #[test]
    fn reports_missing_port_binding() {
        let db = inspect(
            r#"{
                "Name": "/pg",
                "Config": {"Image": "postgres:16", "Env": ["POSTGRES_PASSWORD=x"]},
                "NetworkSettings": {"Ports": {}}
            }"#,
        );
        assert!(!db.supported);
        assert!(db.url.is_none());
        assert!(db.note.contains("puerto"));
    }
}
