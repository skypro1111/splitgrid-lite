import Foundation
@testable import SplitGridKit

func sess(_ id: String, _ build: (inout Session) -> Void = { _ in }) -> Session {
    var s = Session(id: id, paneId: "p1", workspaceId: "w1", agent: "claude", state: "working", startedAt: 1, updatedAt: 1)
    build(&s)
    return s
}

func item(_ seq: Double, id: String? = nil) -> Item {
    Item(id: id ?? "i\(Int(seq))", seq: seq, kind: "assistant", text: "m\(Int(seq))")
}

func producer(_ build: (inout ProducerState) -> Void = { _ in }) -> ProducerState {
    var p = ProducerState(
        producerId: "d:e", deviceId: "d", deviceName: "Mac", envId: "e", envName: "Env", online: true, control: true,
        workspaces: [Workspace(id: "w1", name: "W", panes: [Pane(id: "p1", title: "P", sessionIds: ["s2", "s1"])])],
        sessions: [sess("s1") { $0.startedAt = 1 }, sess("s2") { $0.startedAt = 2; $0.state = "waiting" }])
    build(&p)
    return p
}

func run(_ msgs: [ToViewer], _ s: ViewState = ViewState()) -> ViewState {
    msgs.reduce(s) { viewReducer($0, .msg($1)) }
}

let hello = Hello(producerId: "d:e", deviceId: "d", deviceName: "Mac", envId: "e", envName: "Env", control: true)

func decodeJSON<T: Decodable>(_ t: T.Type, _ json: String) throws -> T {
    try JSONDecoder().decode(T.self, from: Data(json.utf8))
}
