use anyhow::{bail, Result};

const MAX_TMUX_SESSION_NAME_LEN: usize = 64;





pub fn is_prod_environment_with_registry(
    environment: &str,
    registry: Option<&crate::env_labels::Registry>,
) -> bool {
    crate::env_labels::is_prod_environment(environment, registry)
}

pub fn sanitize_tmux_session_name(session_name: &str) -> Result<String> {
    let trimmed = session_name.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_TMUX_SESSION_NAME_LEN
        || trimmed.starts_with('-')
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        bail!(crate::i18n::text("msg.c309fa6bee9a4bbd"));
    }
    Ok(trimmed.to_owned())
}

pub fn build_tmux_attach_command(session_name: &str) -> Result<String> {
    let sanitized = sanitize_tmux_session_name(session_name)?;
    Ok(format!(
        "command -v tmux >/dev/null 2>&1 && exec tmux new-session -A -s {sanitized} || exec \"${{SHELL:-/bin/sh}}\" -l"
    ))
}

pub fn build_tmux_attach_command_for_env(
    session_name: &str,
    is_prod: bool,
) -> Result<Option<String>> {
    if is_prod {
        return Ok(None);
    }
    build_tmux_attach_command(session_name).map(Some)
}

pub fn build_tmux_attach_command_for_environment(
    session_name: &str,
    environment: &str,
    registry: Option<&crate::env_labels::Registry>,
) -> Result<Option<String>> {
    build_tmux_attach_command_for_env(
        session_name,
        is_prod_environment_with_registry(environment, registry),
    )
}






