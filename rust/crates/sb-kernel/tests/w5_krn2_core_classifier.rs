//! `agent-core/routing/task-classifier.test.ts`.

use sb_contracts::agent_core::routing::routing_types::{
    TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_kernel::agent_core::routing::task_classifier::TaskClassifier;

fn classify(prompt: &str) -> TaskClassification {
    TaskClassifier::new().classify(prompt)
}

fn tool(name: &str) -> TaskClassification {
    TaskClassifier::new().classify_tool_call(name)
}

#[test]
fn classifies_trivially_short_prompts_as_conversational_20_chars() {
    assert_eq!(classify("merhaba").r#type, TaskType::Conversational);
    assert_eq!(classify("hello").r#type, TaskType::Conversational);
    assert_eq!(classify("Hi there").r#type, TaskType::Conversational);
}

#[test]
fn classifies_short_code_tasks_normally_20_chars() {
    assert_ne!(
        classify("fix the bug in main.cs").r#type,
        TaskType::Conversational
    );
    assert_eq!(
        classify("What is a monad in FP?").r#type,
        TaskType::SimpleQuestion
    );
}

#[test]
fn classifies_medium_questions_as_simple_question_20_60_chars_with() {
    assert_eq!(
        classify("What is the purpose of this authentication module?").r#type,
        TaskType::SimpleQuestion
    );
}

#[test]
fn classifies_code_generation() {
    let result =
        classify("Create a new service class for handling user authentication with JWT tokens");
    assert_eq!(result.r#type, TaskType::CodeGeneration);
}

#[test]
fn classifies_planning() {
    let result = classify(
        "Plan the architecture for a microservices system with event sourcing and CQRS patterns and shared database and message queue and retry logic",
    );
    assert_eq!(result.r#type, TaskType::Planning);
    assert_eq!(result.complexity, TaskComplexity::Complex);
}

#[test]
fn classifies_debugging_with_cs_error_codes() {
    let result = classify(
        "I'm getting CS0246 when building the solution, the type or namespace could not be found",
    );
    assert_eq!(result.r#type, TaskType::Debugging);
}

#[test]
fn classifies_refactoring() {
    let result =
        classify("Refactor the user service to use dependency injection instead of static methods");
    assert_eq!(result.r#type, TaskType::Refactoring);
}

#[test]
fn classifies_code_review() {
    let result = classify(
        "Review this pull request for potential security issues and code quality improvements in the auth module",
    );
    assert_eq!(result.r#type, TaskType::CodeReview);
}

#[test]
fn classifies_analysis() {
    let result = classify(
        "Analyze the performance characteristics of this database query and explain the execution plan",
    );
    assert_eq!(result.r#type, TaskType::Analysis);
}

#[test]
fn defaults_to_code_generation_for_ambiguous_prompts() {
    let result = classify("Make the dashboard look better with some animations");
    assert_eq!(result.r#type, TaskType::CodeGeneration);
}

#[test]
fn classifies_short_non_english_prompts_as_code_generation_20_chars() {
    assert_eq!(
        classify("Yeni bir servis ekle ve güncelle").r#type,
        TaskType::CodeGeneration
    );
}

#[test]
fn classifies_longer_non_english_prompts_as_code_generation_40_chars() {
    assert_eq!(
        classify("Erstelle einen neuen Service mit Authentifizierung").r#type,
        TaskType::CodeGeneration
    );
    assert_eq!(classify("新しいサービスクラスを作成してください、テストも更新してデプロイしてください、ドキュメントも書いてく").r#type, TaskType::CodeGeneration);
    assert_eq!(classify("创建一个新的用户认证服务并编写全面的单元测试然后更新项目文档和部署配置确保安全性通过验证").r#type, TaskType::CodeGeneration);
    assert_eq!(
        classify("Créer un nouveau service d'authentification avec JWT").r#type,
        TaskType::CodeGeneration
    );
}

#[test]
fn classifies_very_short_non_english_questions_as_conversational_20_chars() {
    assert_eq!(
        classify("TypeScript nedir?").r#type,
        TaskType::Conversational
    );
    assert_eq!(
        classify("これは何ですか？").r#type,
        TaskType::Conversational
    );
    assert_eq!(classify("Was ist das?").r#type, TaskType::Conversational);
    assert_eq!(classify("¿Qué es esto?").r#type, TaskType::Conversational);
}

#[test]
fn classifies_longer_non_english_questions_as_simple_question_20_60_chars_with() {
    assert_eq!(
        classify("TypeScript nedir ve nereye kullanılır?").r#type,
        TaskType::SimpleQuestion
    );
    assert_eq!(
        classify("このプロジェクトの構造はどうなっていますか？").r#type,
        TaskType::SimpleQuestion
    );
}

#[test]
fn classifies_turkish_multi_action_prompt_as_code_generation_with_full_tool_access() {
    let result = classify(
        "proje ne alemde eksiklere bakalım, 100 Level generate eden birden fazla editorümüz var gereksiz yer",
    );
    assert_eq!(result.r#type, TaskType::CodeGeneration);
    assert!([TaskComplexity::Moderate, TaskComplexity::Complex].contains(&result.complexity));
}

#[test]
fn detects_trivial_complexity_for_very_short_prompts() {
    let result = classify("Hi");
    assert_eq!(result.complexity, TaskComplexity::Trivial);
}

#[test]
fn detects_simple_complexity_for_short_prompts() {
    let result = classify("Add a loading spinner to the login page");
    assert_eq!(result.complexity, TaskComplexity::Simple);
}

#[test]
fn complexity_is_length_based_120_chars_complex_best_effort_signal_not_a_gate() {
    assert_eq!(classify("Create a comprehensive authentication system with JWT tokens, refresh token rotation, and role-based access control for the new platform.").complexity, TaskComplexity::Complex);
    assert_eq!(classify("Proje ne alemde eksiklere bakalım ve tamamen kusursuz hale getirelim mi? Benim hatırladığım bir konu vardı, birden fazla editorümüz var.").complexity, TaskComplexity::Complex);
    assert_eq!(classify("Erstelle ein neues Authentifizierungssystem mit JWT-Tokens und aktualisiere alle Tests und deploye es in die Staging-Umgebung.").complexity, TaskComplexity::Complex);
}

#[test]
fn cjk_prompts_get_moderate_complexity_due_to_shorter_char_count_llm_handles_actual_decomposition()
{
    assert_eq!(classify("新しい認証システムを作成し、テストを更新し、ステージング環境にデプロイしてください。それからドキュメントも更新してください。").complexity, TaskComplexity::Moderate);
}

#[test]
fn detects_moderate_for_medium_length_prompts_60_120_chars() {
    let result =
        classify("Create a React component that displays a sortable table with pagination support");
    assert_eq!(result.complexity, TaskComplexity::Moderate);
}

#[test]
fn assigns_low_criticality_to_conversational_messages() {
    let result = classify("What is DI?");
    assert_eq!(result.r#type, TaskType::Conversational);
    assert_eq!(result.complexity, TaskComplexity::Trivial);
    assert_eq!(result.criticality, TaskCriticality::Low);
}

#[test]
fn assigns_medium_criticality_by_default() {
    let result = classify("Add a new endpoint for user profile updates with proper validation");
    assert_eq!(result.criticality, TaskCriticality::Medium);
}

#[test]
fn classifies_destructive_tool_calls_as_critical() {
    let result = tool("file_delete");
    assert_eq!(result.r#type, TaskType::DestructiveOperation);
    assert_eq!(result.criticality, TaskCriticality::Critical);
}

#[test]
fn classifies_shell_exec_as_critical() {
    let result = tool("shell_exec");
    assert_eq!(result.r#type, TaskType::DestructiveOperation);
    assert_eq!(result.criticality, TaskCriticality::Critical);
}

#[test]
fn classifies_git_push_as_critical() {
    let result = tool("git_push");
    assert_eq!(result.r#type, TaskType::DestructiveOperation);
    assert_eq!(result.criticality, TaskCriticality::Critical);
}

#[test]
fn classifies_write_tools_as_medium_criticality() {
    let result = tool("file_write");
    assert_eq!(result.r#type, TaskType::CodeGeneration);
    assert_eq!(result.criticality, TaskCriticality::Medium);
}

#[test]
fn classifies_file_edit_as_medium_criticality() {
    let result = tool("file_edit");
    assert_eq!(result.r#type, TaskType::CodeGeneration);
    assert_eq!(result.criticality, TaskCriticality::Medium);
}

#[test]
fn classifies_read_tools_as_low_criticality() {
    let result = tool("file_read");
    assert_eq!(result.r#type, TaskType::Analysis);
    assert_eq!(result.criticality, TaskCriticality::Low);
}

#[test]
fn classifies_dotnet_build_as_low_criticality() {
    let result = tool("dotnet_build");
    assert_eq!(result.r#type, TaskType::Analysis);
    assert_eq!(result.criticality, TaskCriticality::Low);
}

#[test]
fn classifies_dotnet_test_as_low_criticality() {
    let result = tool("dotnet_test");
    assert_eq!(result.r#type, TaskType::Analysis);
    assert_eq!(result.criticality, TaskCriticality::Low);
}

#[test]
fn defaults_unknown_tools_to_medium_criticality_code_generation() {
    let result = tool("custom_tool");
    assert_eq!(result.r#type, TaskType::CodeGeneration);
    assert_eq!(result.criticality, TaskCriticality::Medium);
}
