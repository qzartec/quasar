pub mod ai_assistant;
pub mod ai_auth;
pub mod ai_auth_ui;
pub mod ai_catalog_ui;
pub mod ai_cloud_auth;
pub mod ai_cloud_cli;
pub mod ai_cloud_routes;
pub mod ai_command_validation;
pub mod ai_connection_ui;
pub mod ai_connections;
pub mod ai_copilot;
pub mod ai_credentials;
pub mod ai_failure;
pub mod ai_gitlab;
pub mod ai_integrations;
pub mod ai_legacy_migration;
pub mod ai_legacy_migration_ui;
pub mod ai_operations_ui;
pub mod ai_protocols;
pub mod ai_provider;
pub mod ai_registry;
pub mod ai_runtime;
pub mod ai_task_budget;
pub mod ai_transport;
pub mod ai_ui_actions;

pub(crate) use quasar_base::{
    ai_security, dpapi, enterprise_policy, export_file, file_picker, file_picker_broker, i18n,
    network_proxy, ssh_permission_identity_parts, storage, tr_format, ui_dialogs, ui_widgets,
    vault_types, AiTerminal,
};



#[cfg(all(any(test, feature = "test-support"), windows))]
pub(crate) use quasar_base::qa_hooks;
