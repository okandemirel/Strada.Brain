//! `tasks/command-detector.test.ts`; one test per `it` and per `it.each` row.

#![allow(clippy::unwrap_used)]

use sb_contracts::tasks::types::{ClassificationResult, ParsedCommand, TaskCommand, TaskRequest};
use sb_goals::tasks::command_detector::{Detection, detect_command};

fn command(text: &str, command: TaskCommand, args: &[&str]) {
    assert_eq!(
        detect_command(&text.into()),
        Detection::Classified(ClassificationResult::Command(ParsedCommand {
            command,
            args: args.iter().map(|a| sb_js::JsString::from(*a)).collect(),
        }))
    );
}

fn request(text: &str) {
    assert!(matches!(
        detect_command(&text.into()),
        Detection::Classified(ClassificationResult::TaskRequest(TaskRequest { .. }))
    ));
}

macro_rules! commands {
    ($($name:ident: $text:literal => $command:ident $args:tt;)+) => {$(
        #[test]
        fn $name() {
            command($text, TaskCommand::$command, &$args);
        }
    )+};
}

macro_rules! requests {
    ($($name:ident: $text:literal;)+) => {$(
        #[test]
        fn $name() {
            request($text);
        }
    )+};
}

#[test]
fn build_me_a_website_returns_task_request_not_intercepted_as_goal() {
    assert_eq!(
        detect_command(&"build me a website".into()),
        Detection::Classified(ClassificationResult::TaskRequest(TaskRequest {
            prompt: "build me a website".into(),
        }))
    );
}

commands! {
    goal_build_a_rest_api_returns_goal_command_with_args: "/goal build a REST API" => Goal ["build", "a", "REST", "API"];
    hedef_rest_api_olustur_returns_goal_command_turkish: "/hedef REST API olustur" => Goal ["REST", "API", "olustur"];
    goal_list_returns_goal_command_with_list_arg: "/goal list" => Goal ["list"];
    goal_cancel_task_abc123_returns_goal_command_with_cancel_args: "/goal cancel task_abc123" => Goal ["cancel", "task_abc123"];
    goal_returns_goal_command_with_empty_args: "/goal" => Goal [];
    autonomous_on_returns_autonomous_command_with_on_arg: "/autonomous on" => Autonomous ["on"];
    autonomous_off_returns_autonomous_command_with_off_arg: "/autonomous off" => Autonomous ["off"];
    autonomous_with_no_args_returns_autonomous_command_status: "/autonomous" => Autonomous [];
    autonomous_on_48_returns_autonomous_command_with_on_and_duration_args: "/autonomous on 48" => Autonomous ["on", "48"];
    otonom_on_returns_autonomous_command_turkish_alias: "/otonom on" => Autonomous ["on"];
    autonomy_off_returns_autonomous_command_alias: "/autonomy off" => Autonomous ["off"];
    otonomi_returns_autonomous_command_turkish_alias_no_args: "/otonomi" => Autonomous [];
    status_returns_status_command: "/status" => Status [];
    cancel_returns_cancel_command: "/cancel" => Cancel [];
    routing_info_returns_routing_command_with_info_arg: "/routing info" => Routing ["info"];
    yonlendirme_info_returns_routing_command_with_info_arg: "/yonlendirme info" => Routing ["info"];
    vault_init_tmp_project_returns_vault_command_with_args: "/vault init /tmp/project" => Vault ["init", "/tmp/project"];
    vault_sync_returns_vault_command_with_no_vaultid_requirement: "/vault sync" => Vault ["sync"];
    run_dotnet_build_returns_run_command_with_the_command_as_args: "/run dotnet build" => Run ["dotnet", "build"];
    calistir_git_status_returns_run_command_turkish_alias: "/calistir git status" => Run ["git", "status"];
    run_with_no_args_returns_run_command_with_empty_args: "/run" => Run [];
    campaign_is_campaign: "/campaign" => Campaign [];
    kampanya_is_campaign: "/kampanya" => Campaign [];
    campaign_revive_is_campaign: "/campaign revive" => Campaign ["revive"];
    insa_is_campaign: "/inşa" => Campaign [];
    measure_is_measure: "/measure" => Measure [];
    olc_is_measure: "/ölç" => Measure [];
    olc_is_measure_2: "/olc" => Measure [];
    guardian_is_guardian: "/guardian" => Guardian [];
    bekci_is_guardian: "/bekçi" => Guardian [];
    still_reads_iptal_et_as_a_command: "iptal et" => Cancel [];
    still_reads_iptal_et_lutfen_as_a_command: "İptal et lütfen." => Cancel [];
    still_reads_cancel_it_as_a_command: "cancel it" => Cancel [];
    still_reads_cancel_task_1a2b3c4d_as_a_command: "cancel task_1a2b3c4d" => Cancel ["task_1a2b3c4d"];
    still_reads_pause_task_as_a_command: "pause task" => Pause [];
    still_reads_duraklat_as_a_command: "duraklat" => Pause [];
    still_reads_devam_et_as_a_command: "devam et" => Resume [];
    still_reads_devam_et_as_a_command_2: "devam et." => Resume [];
    still_reads_devam_et_task_1a2b3c4d_as_a_command: "devam et task_1a2b3c4d" => Resume ["task_1a2b3c4d"];
    still_reads_resume_task_task_1a2b3c4d_as_a_command: "resume task task_1a2b3c4d" => Resume ["task_1a2b3c4d"];
    reads_cancel_it_now_as_the_command: "cancel it now" => Cancel [];
    reads_cancel_it_please_as_the_command: "cancel it, please" => Cancel [];
    reads_cancel_task_right_now_as_the_command: "cancel task right now!" => Cancel [];
    reads_iptal_et_hemen_as_the_command: "iptal et hemen" => Cancel [];
    reads_iptal_et_lutfen_as_the_command: "iptal et, lütfen" => Cancel [];
    reads_pause_it_now_please_as_the_command: "pause it now please" => Pause [];
    reads_duraklat_simdi_as_the_command: "duraklat şimdi" => Pause [];
    reads_devam_et_hemen_as_the_command: "devam et hemen" => Resume [];
    reads_iptal_et_gorevi_as_cancel: "iptal et görevi" => Cancel [];
    reads_iptal_et_bunu_as_cancel: "iptal et bunu" => Cancel [];
    reads_iptal_et_artik_as_cancel: "iptal et artık" => Cancel [];
    reads_iptal_et_su_gorevi_as_cancel: "iptal et şu görevi" => Cancel [];
    reads_iptal_et_bu_isi_as_cancel: "iptal et bu işi" => Cancel [];
    reads_iptal_et_onu_lutfen_as_cancel: "iptal et onu lütfen" => Cancel [];
    reads_iptal_et_gorevi_as_cancel_2: "iptal et gorevi" => Cancel [];
    reads_iptal_et_tesekkurler_as_cancel: "iptal et, teşekkürler" => Cancel [];
    reads_iptal_et_simdilik_as_cancel: "iptal et şimdilik" => Cancel [];
    reads_cancel_it_thanks_as_cancel: "cancel it thanks" => Cancel [];
    reads_cancel_it_thank_you_as_cancel: "cancel it, thank you" => Cancel [];
    reads_cancel_this_as_cancel: "cancel this" => Cancel [];
    reads_cancel_that_task_as_cancel: "cancel that task" => Cancel [];
    reads_cancel_the_task_please_as_cancel: "cancel the task, please" => Cancel [];
    reads_cancel_the_current_task_for_now_as_cancel: "cancel the current task for now" => Cancel [];
    reads_cancel_it_for_now_thanks_as_cancel: "cancel it for now, thanks" => Cancel [];
    reads_cancel_it_thanks_as_cancel_2: "cancel it. thanks" => Cancel [];
    reads_iptal_et_tesekkurler_as_cancel_2: "iptal et. teşekkürler" => Cancel [];
    reads_cancel_it_thank_you_as_cancel_2: "cancel it! thank you" => Cancel [];
    reads_duraklat_bunu_as_pause: "duraklat bunu" => Pause [];
    reads_duraklat_su_gorevi_as_pause: "duraklat şu görevi" => Pause [];
    reads_pause_it_for_now_as_pause: "pause it for now" => Pause [];
    reads_pause_this_task_as_pause: "pause this task" => Pause [];
    reads_pause_that_thanks_as_pause: "pause that, thanks" => Pause [];
    keeps_the_task_id_named_after_those_words: "iptal et görevi task_1a2b3c4d" => Cancel ["task_1a2b3c4d"];
}

requests! {
    treats_iptal_etme_as_a_request: "iptal etme";
    treats_cancel_items_that_are_older_than_a_week_as_a_request: "cancel items that are older than a week";
    treats_cancel_it_only_if_the_build_fails_as_a_request: "cancel it only if the build fails";
    treats_duraklatma_menusu_ekle_as_a_request: "duraklatma menüsü ekle";
    treats_pause_items_in_the_queue_should_be_grey_as_a_request: "pause items in the queue should be grey";
    treats_devam_etme_as_a_request: "devam etme";
    treats_devam_et_sonra_menuye_bir_dugme_ekle_as_a_request: "devam et, sonra menüye bir düğme ekle";
    treats_resume_tasks_page_needs_a_filter_as_a_request: "resume tasks page needs a filter";
    but_treats_iptal_et_butonu_ekle_as_a_request: "iptal et butonu ekle";
    but_treats_iptal_et_bunu_ve_yenisini_yaz_as_a_request: "iptal et bunu ve yenisini yaz";
    but_treats_iptal_et_gorevi_listesinden_sil_as_a_request: "iptal et görevi listesinden sil";
    but_treats_cancel_the_task_list_feature_as_a_request: "cancel the task list feature";
    but_treats_cancel_this_order_when_the_cart_is_empty_as_a_request: "cancel this order when the cart is empty";
    but_treats_cancel_that_subscription_as_a_request: "cancel that subscription";
    but_treats_pause_this_menu_while_the_dialog_is_open_as_a_request: "pause this menu while the dialog is open";
    but_treats_cancel_it_add_a_logout_button_as_a_request: "cancel it. add a logout button";
    but_treats_iptal_et_sonra_menuyu_yaz_as_a_request: "iptal et. sonra menüyü yaz";
    but_treats_thanks_cancel_button_is_broken_as_a_request: "thanks, cancel button is broken";
    but_treats_cancel_task_1a2b3c4d_task_5e6f7a8b_as_a_request: "cancel task_1a2b3c4d task_5e6f7a8b";
}
