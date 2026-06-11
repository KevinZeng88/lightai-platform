pub use crate::agent_tasks::{notify_agent_tasks, poll_agent_task, record_agent_task_result};

mod gateway;
mod instance_logs;
mod instances;
mod model_catalog;
mod model_files;
mod model_trash;
mod runtimes;
mod support;

pub use gateway::{check_gateway, read_gateway_log, restart_gateway, start_gateway, stop_gateway};
pub use instance_logs::{
    frontend_error_summary, ollama_model_list, read_agent_log, recent_error_summary,
    refresh_instance_logs,
};
pub use instances::{
    check_model_instance, create_model_instance, delete_model_instance, list_model_instances,
    model_instance, start_model_instance, stop_model_instance, test_model_instance,
    update_model_instance,
};
pub use model_catalog::{create_model, delete_model, list_models, model, update_model};
pub use model_files::{
    create_model_file, delete_model_file, list_model_files, model_file,
    queue_model_file_verification, update_model_file,
};
pub use model_trash::{
    cleanup_model_file_trash, create_model_file_trash, delete_model_file_trash,
    list_model_file_trash,
};
pub use runtimes::{
    check_runtime_environment, create_runtime_environment, delete_runtime_environment,
    list_docker_images, list_runtime_environments, runtime_environment, update_runtime_environment,
};
pub use support::DomainError;

pub(crate) use instances::update_instance_check;
pub(crate) use model_trash::update_trash_failure;
use support::{
    bool_to_int, ensure_model_exists, ensure_node_exists, ensure_node_online, int_to_bool,
    map_sqlx_conflict, node_online, now_unix_secs, validate_backend, validate_deploy_type,
    validate_json_field, validate_model_type, validate_non_empty, validate_one_of, validate_path,
    validate_runtime_entrypoints, DOCKER_IMAGE_LIST_TIMEOUT_SECS, INSTANCE_LOG_TIMEOUT_SECS,
    LOG_READ_TIMEOUT_SECS, MODEL_FILE_CLEANUP_TIMEOUT_SECS, MODEL_FILE_VERIFY_TIMEOUT_SECS,
    MODEL_INSTANCE_TASK_TIMEOUT_SECS,
};
