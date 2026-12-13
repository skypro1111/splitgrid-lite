import Foundation
import Testing
@testable import SplitGridKit

@Suite struct ModelTests {
    private func cmd(_ name: String, args: String? = nil) -> SlashCommand { SlashCommand(name: name, description: nil, source: "builtin", args: args) }

    @Test func choicesComeFromTheHintElseTheBuiltInList() {
        #expect(modelChoices(cmd("model", args: "[opus|sonnet]")) == ["opus", "sonnet"])
        #expect(modelChoices(cmd("model", args: "[model]")) == ["model"])
        #expect(modelChoices(cmd("model", args: "<name here>")) == ["default", "opus", "fable", "sonnet", "haiku"])
        #expect(modelChoices(nil) == ["default", "opus", "fable", "sonnet", "haiku"])
    }

    @Test func addedOnlyForClaudeSessionsThatLackIt() {
        let list = [cmd("clear"), cmd("resume")]
        #expect(withModel(list, agent: "claude").map(\.name) == ["clear", "model", "resume"])
        #expect(withModel(list, agent: "antigravity").map(\.name) == ["clear", "resume"])
        #expect(withModel([], agent: "claude").isEmpty, "no list from the window: nothing to send it with")
        let own = [cmd("model", args: "[opus]")]
        #expect(withModel(own, agent: "claude") == own)
    }

    @Test func queryFilterAndCurrent() {
        #expect(modelQuery("/model") == nil)
        #expect(modelQuery("/model ") == "")
        #expect(modelQuery("/model  so ") == "so")
        #expect(modelQuery("/models") == nil)
        #expect(filterModels(["default", "opus", "sonnet"], "S") == ["sonnet"])
        #expect(filterModels(["default", "opus"], "") == ["default", "opus"])
        #expect(modelMatches("opus", current: "Opus 5.5"))
        #expect(!modelMatches("sonnet", current: "Opus 5.5"))
        #expect(!modelMatches("default", current: "Default"))
        #expect(!modelMatches("opus", current: nil))
    }

    @Test func sessionDecodesItsModel() throws {
        let json = #"{"id":"s","paneId":"p","workspaceId":"w","agent":"claude","state":"done","startedAt":1,"updatedAt":1,"pending":null,"model":"Opus 5.5"}"#
        let s = try JSONDecoder().decode(Session.self, from: Data(json.utf8))
        #expect(s.model == "Opus 5.5")
    }
}
