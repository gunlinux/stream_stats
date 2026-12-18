use std::env;

#[derive(Clone, Debug)]
pub struct Config {
    pub database_url: String,
    pub app_name: String,
    pub environment: String,
    pub debug: bool,
    pub sentry_dsn: String,
    pub sentry_traces_sample_rate: f64,
    pub api_prefix: String,
    pub api_token: String,
    pub cors_origins: Vec<String>,
    pub host: String,
    pub port: u16,
}

fn env_or(name: &str, default: &str) -> String {
    env::var(name)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn parse_bool(value: &str, default: bool) -> bool {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => true,
        "0" | "false" | "no" | "off" => false,
        "" => default,
        _ => default,
    }
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let api_token = env::var("API_TOKEN").unwrap_or_default();
        if api_token.is_empty() {
            return Err("API_TOKEN must be set to a non-empty value".to_string());
        }

        let cors_origins = env_or(
            "CORS_ORIGINS",
            "http://localhost:8000,http://127.0.0.1:8000",
        )
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();

        let port = env_or("PORT", "8001")
            .parse::<u16>()
            .map_err(|e| format!("invalid PORT: {e}"))?;

        Ok(Self {
            database_url: env_or(
                "DATABASE_URL",
                "postgresql://postgres:postgres@localhost:5432/postgres",
            ),
            app_name: env_or("APP_NAME", "FastAPI App"),
            environment: env_or("ENVIRONMENT", "development"),
            debug: parse_bool(&env_or("DEBUG", "true"), true),
            sentry_dsn: env::var("SENTRY_DSN").unwrap_or_default(),
            sentry_traces_sample_rate: env_or("SENTRY_TRACES_SAMPLE_RATE", "1.0")
                .parse::<f64>()
                .unwrap_or(1.0),
            api_prefix: env_or("API_PREFIX", "/api/v1"),
            api_token,
            cors_origins,
            host: env_or("HOST", "127.0.0.1"),
            port,
        })
    }
}
