//! Fixture-backed checks for the native addressed_to_agent port.

use freefall_runtime::addressed::{
    addressed, addressed_probability, choice_words, clean_transcript, is_stop, unread_words,
};
use serde_json::Value;
use std::time::Instant;

const FINAL: f64 = 0.5;

fn fixture(name: &str) -> Value {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn strings(value: &Value, key: &str) -> Vec<String> {
    value[key]
        .as_array()
        .unwrap_or_else(|| panic!("{key} is an array"))
        .iter()
        .map(|v| v.as_str().expect("string entry").to_owned())
        .collect()
}

fn p(text: &str) -> f64 {
    addressed_probability(text)
}

fn accepted(lines: &[String]) -> Vec<String> {
    lines.iter().filter(|t| p(t) >= FINAL).cloned().collect()
}

fn rejected(lines: &[String]) -> Vec<String> {
    lines.iter().filter(|t| p(t) < FINAL).cloned().collect()
}

#[test]
fn the_set_is_balanced_over_ten_scenarios() {
    let set = fixture("addressed_set.json");
    let scenarios = set["scenarios"].as_object().expect("scenarios");
    assert_eq!(scenarios.len(), 10);
    for scenario in scenarios.values() {
        assert_eq!(strings(scenario, "request").len(), 10);
        assert_eq!(strings(scenario, "background").len(), 10);
    }
}

fn set_halves(set: &Value, half: &str) -> Vec<String> {
    set["scenarios"]
        .as_object()
        .expect("scenarios")
        .values()
        .flat_map(|s| strings(s, half))
        .collect()
}

const MISSED: [&str; 5] = [
    "Go to the weather forecast for Lisbon.",
    "Put on something relaxing.",
    "Add lunch with Ben to Thursday.",
    "Block out tomorrow morning for focused work.",
    "Find running shoes in size ten.",
];

#[test]
fn requests_in_the_set_reach_the_planner() {
    let set = fixture("addressed_set.json");
    let mut lines = set_halves(&set, "request");
    lines.extend(strings(&set["issue"], "request"));
    let mut got = rejected(&lines);
    got.sort();
    let mut want: Vec<String> = MISSED.iter().map(|s| s.to_string()).collect();
    want.sort();
    assert_eq!(got, want);
}

#[test]
fn background_in_the_set_never_reaches_the_planner() {
    let set = fixture("addressed_set.json");
    let mut lines = set_halves(&set, "background");
    lines.extend(strings(&set["issue"], "background"));
    assert!(accepted(&lines).is_empty());
}

#[test]
fn the_held_out_set_stays_where_it_was() {
    let held = fixture("addressed_heldout.json");
    let requests = accepted(&strings(&held, "request")).len();
    let background = accepted(&strings(&held, "background")).len();
    assert!(requests >= 54, "requests {requests}");
    assert!(background <= 2, "background {background}");
}

#[test]
fn the_issue_table() {
    for (text, ok) in [
        ("Open the shop page.", true),
        ("The shop is open today.", false),
        ("The shop is busy today.", false),
        ("Bring up the shop page.", true),
        ("James, can you proofread the first paragraph?", false),
    ] {
        assert_eq!(p(text) >= FINAL, ok, "{text}");
    }
}

const TO_A_PERSON: [&str; 25] = [
    "Mark said the invoice was already paid.",
    "Email is down again.",
    "Can you pause it, Maya?",
    "Text me when you get there.",
    "Tell your sister dinner is ready.",
    "Go to bed, it's late.",
    "Check this out.",
    "Turn left at the next light.",
    "Make sure you lock the door.",
    "What did you think of the movie?",
    "I'll open the window in a minute.",
    "Hey Sam, could you open the door?",
    "Can you open this jar for me?",
    "turn the oven down to 180",
    "Start the car, I'll be down in a minute",
    "Drop the gun! Drop it now!",
    "Stop running in the hallway.",
    "Where are my keys?",
    "Track three is my favorite on the album",
    "Like I said we need to leave by six",
    "can you pause it, maya",
    "Ольга, close the window",
    "Freefall is my favorite ride at the fair",
    "Kannst du mir bitte das Salz geben?",
    "Abra, use teleport!",
];

#[test]
fn speech_to_a_person_is_ignored() {
    for text in TO_A_PERSON {
        assert!(p(text) < FINAL, "{text} -> {}", p(text));
    }
}

const REQUESTED: [&str; 15] = [
    "freefall, what is this",
    "Okay, so open the downloads folder.",
    "Please open the browser",
    "Could you please archive this?",
    "I'm running late. Message Alex that I'm running late.",
    "Look up the train times to Porto.",
    "Pause it, please.",
    "Reply with thank you.",
    "Open the report, freefall.",
    "Hola freefall, pon música",
    "open gmail",
    "Stop.",
    "Open the find bar.",
    "Click the Search button.",
    "Scroll down.",
];

#[test]
fn requests_are_heard() {
    for text in REQUESTED {
        assert!(p(text) >= FINAL, "{text} -> {}", p(text));
    }
}

#[test]
fn other_languages_keep_their_request_verbs() {
    assert!(p("abre una pestaña nueva") >= FINAL);
    assert!(p("打开一个新标签页") >= FINAL);
    assert!(p("we had such a nice day") < FINAL);
}

fn not_heard(lines: &[&str]) {
    for text in lines {
        assert!(
            p(text) >= FINAL,
            "heard as room speech: {text} -> {}",
            p(text)
        );
    }
}

fn not_ignored(lines: &[&str]) {
    for text in lines {
        assert!(p(text) < FINAL, "ignored: {text} -> {}", p(text));
    }
}

#[test]
fn the_authors_lines_come_out_as_they_labelled_them() {
    let author = fixture("addressed_oatnayuy.json");
    for text in strings(&author, "request") {
        assert!(p(&text) >= FINAL, "missed {text:?} -> {}", p(&text));
    }
    for text in strings(&author, "background") {
        assert!(p(&text) < FINAL, "triggered {text:?} -> {}", p(&text));
    }
    assert!(
        author["source"]
            .as_str()
            .is_some_and(|s| s.contains("oatnayuy"))
    );
}

#[test]
fn verbs_only_a_computer_does_win_back_the_lost_requests() {
    not_heard(&[
        "Revert the last change.",
        "Reopen the tab I just closed.",
        "Transcribe this.",
    ]);
}

#[test]
fn export_import_restore_and_preview_need_a_thing_on_the_computer() {
    not_heard(&[
        "Can you restore the file I just deleted?",
        "Export this as a PDF.",
        "Preview this page.",
    ]);
    not_ignored(&[
        "Restore the old chair this weekend",
        "Export the wine to Canada next year",
        "Preview the movie trailer with the kids tonight",
        "Restore order in the room.",
        "Recover from the flu first.",
        "Reorder the dog food.",
    ]);
}

#[test]
fn more_things_on_the_computer_make_a_shared_verb_a_request() {
    not_heard(&[
        "Show the changes since my last commit.",
        "Connect to my airpods.",
        "Track my latest order.",
        "Check my flight for tomorrow.",
    ]);
    not_ignored(&[
        "Put the chairs in order.",
        "Keep the receipts in order.",
        "Cut the branch by the fence.",
        "The weather is lovely today.",
        "We booked a flight to Rome.",
        "Did you check the weather?",
    ]);
}

#[test]
fn sign_and_log_in_or_out_only_of_the_computer() {
    not_heard(&[
        "Sign me out.",
        "Sign me out of this account.",
        "Log in.",
        "Log in, please.",
        "Sign in to Slack.",
    ]);
    not_ignored(&[
        "Sign in at the front desk please",
        "Sign up for the marathon.",
        "Log the hours on paper.",
        "Log in at the gate when you arrive.",
    ]);
}

#[test]
fn roll_back_needs_something_on_the_computer() {
    not_heard(&[
        "Roll back the last commit",
        "Roll back the update.",
        "Roll back my last edit.",
    ]);
    not_ignored(&[
        "Roll back the rug before they come",
        "Roll the dough out thin.",
        "Roll down the window.",
    ]);
}

#[test]
fn double_is_a_request_only_as_a_click() {
    not_heard(&["Double click the icon."]);
    not_ignored(&["Double the recipe."]);
}

#[test]
fn tap_view_use_and_leave_need_something_on_the_computer() {
    not_heard(&[
        "Tap the blue button.",
        "View this attachment.",
        "Use dark mode.",
        "Leave this group chat.",
    ]);
    not_ignored(&[
        "See this? It's broken again.",
        "Use it wisely.",
        "Leave it there.",
        "Leave the dog alone.",
        "See you tomorrow.",
        "Tap the glass gently.",
    ]);
}

#[test]
fn read_this_out_loud_is_a_request() {
    not_heard(&[
        "Read this out loud.",
        "Read it aloud.",
        "Read this page out loud.",
    ]);
    not_ignored(&["Read the room."]);
}

#[test]
fn a_wish_is_a_request_only_about_the_speakers_own_things() {
    not_heard(&[
        "I want to change my desktop wallpaper.",
        "I'd like to mute my notifications.",
    ]);
    not_ignored(&[
        "I want to see the photos from the trip.",
        "I want to call my mom later.",
        "I'd like to go home.",
    ]);
}

#[test]
fn a_question_names_a_thing_on_the_computer_not_an_activity() {
    not_heard(&[
        "What song is this?",
        "Which tab has the form?",
        "Who sent this email?",
        "What's on my calendar tomorrow?",
        "Where's my order from Best Buy?",
    ]);
    not_ignored(&[
        "Who took notes at the retreat?",
        "Who wrote the paragraph about the retreat?",
        "Who's taking notes today?",
        "Who has the code for the gate?",
        "What did you think of the flight?",
    ]);
}

#[test]
fn get_give_keep_end_and_tidy_need_a_thing_on_the_computer() {
    not_heard(&[
        "Get rid of all that junk mail.",
        "Give me a new terminal down here.",
        "Keep my display awake for the next hour.",
        "End my current call.",
        "Give me the code from the email.",
        "Can you tidy up the spacing in this document?",
    ]);
    not_ignored(&[
        "Get the order ready for table five",
        "Give me the code for the door",
        "Use the calculator in the drawer",
        "Leave the display in the window",
        "End the call when grandma is tired",
        "Keep the receipt for the flight",
        "Get the headphones off the floor",
        "Tidy the basket on the porch",
        "See the build crew at noon",
        "Get ready, we're leaving.",
        "Get that for me, would you?",
        "Can you get me a glass of water?",
        "Give it here.",
        "Give her the keys.",
        "Could you give me a minute?",
        "Keep the change.",
        "Keep it down, the baby's asleep.",
        "End of story.",
        "Tidy up your room.",
        "Tidy up the garage before dinner.",
    ]);
}

#[test]
fn take_bring_pull_and_look_ask_about_a_thing_pointed_at_or_brought_back() {
    not_heard(&[
        "Take the team lunch off my calendar.",
        "Bring back this draft.",
        "Can you bring back the draft I was working on?",
    ]);
    not_ignored(&[
        "Take the cake out of the oven.",
        "Bring the mail in.",
        "Bring my coat, it's cold.",
        "Bring back the chairs.",
        "Bring the speaker to the garden",
    ]);
}

const EVERYDAY_ALONE: [&str; 6] = [
    "Get me directions to the airport.",
    "Go to the weather forecast for Lisbon.",
    "Find me the cheapest flight to Lisbon next weekend.",
    "Use the calculator",
    "End the call on my side.",
    "Keep the display awake for the next hour.",
];

#[test]
fn everyday_words_count_only_when_pointed_at() {
    not_ignored(&EVERYDAY_ALONE);
    not_heard(&[
        "Check my flight for tomorrow.",
        "Open this recipe.",
        "Put two of these in my basket.",
    ]);
    not_ignored(&[
        "What's the address of the party",
        "Look at the directions on the box",
        "Where did my last call with the doctor go so wrong",
        "Which recipe did you like",
    ]);
}

#[test]
fn the_review_probes_room_lines_never_reach_the_planner() {
    let room = fixture("addressed_room_review.json");
    let background = strings(&room, "background");
    assert!(accepted(&background).is_empty());
    let unsure: Vec<_> = background
        .iter()
        .filter(|t| addressed(t) >= 0.65)
        .cloned()
        .collect();
    assert!(unsure.is_empty(), "{unsure:?}");
}

#[test]
fn the_blind_room_set_triggers_no_more_than_main() {
    let room = fixture("addressed_room_blind.json");
    let background = strings(&room, "background");
    assert_eq!(background.len(), 100);
    let over = accepted(&background);
    assert!(over.len() <= 5, "{over:?}");
}

#[test]
fn two_words_or_a_hyphen_can_name_a_thing_on_the_computer() {
    not_heard(&[
        "Make another copy on the external drive.",
        "Start the local server on port eight thousand.",
        "Get the latest budget sheet on screen.",
        "Connect me to the office Wi-Fi.",
        "Send it by e-mail.",
    ]);
    not_ignored(&[
        "He wants a well-built house.",
        "The server brought the bill.",
    ]);
}

#[test]
fn a_wish_for_a_thing_on_the_computer_is_a_request() {
    not_heard(&[
        "I'd like a PDF of this version.",
        "I want a screenshot of just this part.",
        "I'd like the invoice attached to my reply.",
    ]);
    not_ignored(&[
        "I'd like a coffee.",
        "I want a dog.",
        "I'd like the steak, medium rare.",
        "I want the window seat.",
    ]);
}

#[test]
fn a_question_about_the_speakers_own_thing_may_be_in_the_past() {
    not_heard(&["Where did my last download end up?"]);
    not_ignored(&[
        "Where did my keys go?",
        "When did my mom call?",
        "Where did you put my phone?",
        "What did you do with my coat?",
    ]);
}

#[test]
fn mark_as_sets_a_status_only_an_app_keeps() {
    not_heard(&[
        "Mark everything from the school as important.",
        "Flag it as spam.",
    ]);
    not_ignored(&["Mark my words.", "Mark him as present."]);
}

#[test]
fn putting_things_away_or_leaving_a_job_to_someone_is_for_a_person() {
    not_ignored(&[
        "Put the laptop away, it's dinner time.",
        "Leave the call to me.",
    ]);
    not_heard(&[
        "Put the file in the shared folder.",
        "Leave this group chat.",
    ]);
}

#[test]
fn the_authors_full_set() {
    let author = fixture("addressed_oatnayuy.json");
    let pairs = author["pairs"].as_array().expect("pairs");
    assert_eq!(pairs.len(), 90);
    let requests: Vec<String> = pairs
        .iter()
        .map(|p| p["request"].as_str().expect("request").to_owned())
        .collect();
    let background: Vec<String> = pairs
        .iter()
        .map(|p| p["background"].as_str().expect("background").to_owned())
        .collect();
    let reached = accepted(&requests).len();
    let triggered = accepted(&background);
    assert!(reached >= 66, "reached {reached}");
    assert!(triggered.is_empty(), "triggers {triggered:?}");
    assert!(
        background
            .iter()
            .any(|t| t == "Who took notes at the retreat?")
    );
    assert!(p("Who took notes at the retreat?") < FINAL);
}

#[test]
fn unread_words_reads_what_is_shown() {
    const COVERED: &str = "\
Save|Open|Edit|New Folder|Bold|Naïve Bayes|Café|7|+|OK|\
Guardar|Abrir|Añadir|Configuración|Búsqueda|Más tarde|Pingüino|Cancelar|¿Qué es esto?|Atrás|\
Enregistrer|Ouvrir|Précédent|Où|Paramètres|À propos|Œuvres|Reçus|Fenêtre|Île|Noël|Annuler|\
Speichern|Öffnen|Zurück|Über|Größe ändern|Schließen|Hinzufügen|Abbrechen|\
Salvar|Configurações|Início|Opções|Não|Avançar|Área de trabalho|Você|\
Salva|Apri|Più|Perché|Modalità|Proprietà|Così|Annulla";
    for name in COVERED.split('|') {
        assert_eq!(unread_words(name), 0, "{name}");
    }
    assert_eq!(unread_words("Usun\u{301}"), 1);
    assert_eq!(unread_words("İptal"), 1);
    assert_eq!(unread_words("Ｓａｖｅ"), 0);
    assert_eq!(unread_words("Straße ﬁle"), 0);
    assert_eq!(unread_words("Удалить 删除 ลบ"), 0);
    for name in [
        "Usuń",
        "Wyślij",
        "Zapłać",
        "Gỡ bỏ",
        "Ištrinti",
        "Dzēst",
        "Șterge",
        "Obriši",
        "Eyða",
        "Odstrániť",
        "Wyślij",
        "Zapłać",
        "Åbn",
    ] {
        assert!(unread_words(name) > 0, "{name}");
    }
    assert_eq!(unread_words("Gönder"), 0);
}

#[test]
fn stop_words_and_transcripts() {
    assert!(is_stop("Stop."));
    assert!(is_stop("stop stop"));
    assert!(is_stop("please stop"));
    assert!(is_stop("arrête"));
    assert!(!is_stop("stop the music"));
    assert_eq!(
        clean_transcript("  [BLANK_AUDIO] open the page  "),
        "open the page"
    );
    assert_eq!(clean_transcript("Um, open the page."), "Um, open the page.");
    assert_eq!(clean_transcript("[BLANK_AUDIO]"), "");
    assert_eq!(clean_transcript("translate (hello)"), "translate (hello)");
    assert_eq!(clean_transcript("stop (2)"), "stop (2)");
}

#[test]
fn choice_words_follow_python_word_tokens() {
    let words = choice_words("Open the Café, then pick option-tab_2!");
    for expected in ["open", "the", "café", "then", "pick", "option", "tab_2"] {
        assert!(
            words.contains(expected),
            "{expected} missing from {words:?}"
        );
    }
    assert!(!words.contains("caf"));
    let empty = choice_words("");
    assert!(empty.is_empty());
}

#[test]
fn long_input_stays_fast() {
    let start = Instant::now();
    for text in [
        ",".repeat(160_000),
        "um ".repeat(50_000),
        "open the page and ".repeat(9_000),
    ] {
        let _ = p(&text);
    }
    let elapsed = start.elapsed();
    assert!(elapsed.as_secs_f64() < 2.0, "{elapsed:?}");
}
