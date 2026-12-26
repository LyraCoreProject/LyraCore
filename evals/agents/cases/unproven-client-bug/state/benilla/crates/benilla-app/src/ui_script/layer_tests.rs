/// Types `line` into the chat box and sends it through the stock `ChatEdit_ParseText`
/// (`ChatFrame.lua:2087`), counting the `HELP_TEXT_SIMPLE` lines it prints.
fn type_line(s: &UiScript, line: &str) -> i64 {
    s.run(&format!(
        r#"HELPS = 0
           local box = ChatFrameEditBox
           box.chatFrame = box.chatFrame or DEFAULT_CHAT_FRAME
           local frame = box.chatFrame
           local add = frame.AddMessage
           frame.AddMessage = function(f, text, r, g, b, id)
               if text == HELP_TEXT_SIMPLE then HELPS = HELPS + 1 end
               return add(f, text, r, g, b, id)
           end
           box:SetText({line:?})
           ChatEdit_ParseText(box, 1)
           frame.AddMessage = add"#
    ))
    .unwrap_or_else(|e| panic!("{line}: {e}"));
    s.eval("return HELPS").unwrap()
}

/// The layer's player commands are plain `SlashCmdList` rows: `/reload` runs `ReloadUI()`,
/// `/errors` (`/err`) toggles the log and `/errors clear` empties it. 1.12 has no `/convertraid`
/// (the Raid tab's button converts, `RaidFrame.lua:63-71`), so it answers `HELP_TEXT_SIMPLE`, and
/// the forwarding hook `SubmitChatInput` is gone.
#[test]
fn the_layers_commands_are_slash_rows_and_convertraid_is_unknown() {
    benilla_formats::wow_data_or_skip!();
    let _l = ENV_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut s, failures) = production_load("slash", false);
    assert!(failures.is_empty(), "load failures: {failures:#?}");
    assert!(s.eval::<bool>("return SubmitChatInput == nil").unwrap());

    s.take_session_requests();
    assert_eq!(type_line(&s, "/reload"), 0);
    assert_eq!(
        s.take_session_requests(),
        [benilla_ui::script::SessionRequest::ReloadUi],
        "/reload is ReloadUI()"
    );
    assert!(
        s.take_chat_input().is_empty(),
        "nothing is handed to the host"
    );

    assert_eq!(type_line(&s, "/errors"), 0);
    assert!(s
        .eval::<bool>("return BenillaScriptLogFrame:IsVisible()")
        .unwrap());
    assert_eq!(type_line(&s, "/err"), 0);
    assert!(!s
        .eval::<bool>("return BenillaScriptLogFrame:IsVisible()")
        .unwrap());
    s.run("BenillaScriptLog_Record('kept')").unwrap();
    assert_eq!(type_line(&s, "/errors  clear "), 0);
    assert_eq!(
        s.eval::<i64>("return table.getn(BenillaScriptLog.rows)")
            .unwrap(),
        0,
        "/errors clear empties the log"
    );

    assert_eq!(type_line(&s, "/convertraid"), 1, "the unknown-command line");
    assert!(s.take_chat_input().is_empty());
    assert!(s.errors().is_empty(), "script errors: {:?}", s.errors());
}
