use runeshot_domain::{
    CountdownDuration, RecordingAction, RecordingFailure, RecordingFailureCode, RecordingState,
    RecordingStateKind, RecordingStateMachine, StartMode,
};

#[test]
fn countdown_duration_is_validated_and_serde_cannot_bypass_it() {
    assert!(CountdownDuration::new(0).is_err());
    assert!(CountdownDuration::new(60_001).is_err());

    let duration = CountdownDuration::new(3_000).unwrap();
    assert_eq!(duration.milliseconds(), 3_000);
    assert_eq!(serde_json::to_string(&duration).unwrap(), "3000");
    assert_eq!(
        serde_json::from_str::<CountdownDuration>("3000").unwrap(),
        duration
    );
    assert!(serde_json::from_str::<CountdownDuration>("0").is_err());
}

#[test]
fn instant_recording_can_pause_stop_and_finalize() {
    let mut machine = RecordingStateMachine::new();
    machine
        .apply(RecordingAction::Start(StartMode::Instant))
        .unwrap();
    assert_eq!(machine.state(), &RecordingState::Recording);

    machine.apply(RecordingAction::Pause).unwrap();
    assert_eq!(machine.state(), &RecordingState::Paused);
    machine.apply(RecordingAction::Resume).unwrap();
    machine.apply(RecordingAction::Stop).unwrap();
    assert_eq!(machine.state(), &RecordingState::Finalizing);
    machine.apply(RecordingAction::Finalize).unwrap();
    assert_eq!(machine.state(), &RecordingState::Completed);
    assert!(machine.state().is_terminal());
}

#[test]
fn countdown_must_elapse_before_recording() {
    let mut machine = RecordingStateMachine::new();
    let duration = CountdownDuration::new(5_000).unwrap();
    machine
        .apply(RecordingAction::Start(StartMode::Countdown(duration)))
        .unwrap();
    assert_eq!(machine.state(), &RecordingState::Countdown { duration });

    let error = machine.apply(RecordingAction::Pause).unwrap_err();
    assert_eq!(error.state, RecordingStateKind::Countdown);
    assert_eq!(machine.state(), &RecordingState::Countdown { duration });

    machine.apply(RecordingAction::CountdownElapsed).unwrap();
    assert_eq!(machine.state(), &RecordingState::Recording);
}

#[test]
fn cancel_is_valid_during_countdown_recording_pause_and_finalize() {
    let preparations = [
        vec![RecordingAction::Start(StartMode::Countdown(
            CountdownDuration::new(3_000).unwrap(),
        ))],
        vec![RecordingAction::Start(StartMode::Instant)],
        vec![
            RecordingAction::Start(StartMode::Instant),
            RecordingAction::Pause,
        ],
        vec![
            RecordingAction::Start(StartMode::Instant),
            RecordingAction::Stop,
        ],
    ];

    for actions in preparations {
        let mut machine = RecordingStateMachine::new();
        for action in actions {
            machine.apply(action).unwrap();
        }
        machine.apply(RecordingAction::Cancel).unwrap();
        assert_eq!(machine.state(), &RecordingState::Cancelled);
    }
}

#[test]
fn failures_are_terminal_and_reset_starts_a_fresh_session() {
    let mut machine = RecordingStateMachine::new();
    machine
        .apply(RecordingAction::Start(StartMode::Instant))
        .unwrap();
    machine
        .apply(RecordingAction::Fail(RecordingFailure::new(
            RecordingFailureCode::Encoder,
            "hardware encoder disconnected",
        )))
        .unwrap();

    let RecordingState::Failed(failure) = machine.state() else {
        panic!("expected failure state");
    };
    assert_eq!(failure.code(), RecordingFailureCode::Encoder);
    assert_eq!(failure.message(), "hardware encoder disconnected");
    assert!(machine.apply(RecordingAction::Stop).is_err());

    machine.apply(RecordingAction::Reset).unwrap();
    assert_eq!(machine.state(), &RecordingState::Ready);
}

#[test]
fn invalid_transitions_do_not_mutate_state() {
    let mut machine = RecordingStateMachine::new();
    let error = machine.apply(RecordingAction::Pause).unwrap_err();
    assert_eq!(error.state, RecordingStateKind::Ready);
    assert_eq!(error.action, "pause");
    assert_eq!(machine.state(), &RecordingState::Ready);
}
