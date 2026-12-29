import SwiftUI

/// Setup's gatekeeper screen: the scripted demonstration of the gate
/// checking an agent's steps against what it was asked. Nothing here is
/// judged or saved.
struct GatekeeperView: View {
    @Bindable var flow: Onboarding

    var body: some View {
        StepPage(title: "Your request sets the boundaries",
                 lead: "Plow checks agent actions against your intent and blocks steps that go beyond it.",
                 leadFitsHeadline: true, inset: 32) {
            GateDemo(staged: flow.stagedGate)
        }
    }
}
