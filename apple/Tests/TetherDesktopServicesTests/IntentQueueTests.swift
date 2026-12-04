import Foundation
import Testing
@testable import TetherDesktopServices

@Suite("A Shortcut's request, waiting on the desktop")
@MainActor
struct IntentQueueTests {
  @Test func aRequestIsTakenOnceAndItsAnswerReachesTheShortcut() async throws {
    let queue = IntentQueue()
    let asking = Task { try await queue.ask(["kind": "run", "host": "lab", "command": "uptime"]) }
    while queue.count == 0 { await Task.yield() }
    let taken = queue.take()
    #expect(taken.count == 1)
    #expect(taken[0]["command"] == "uptime")
    #expect(queue.take().isEmpty, "taken once")
    let id = try #require(taken[0]["id"])
    try queue.answer(["id": id, "value": ["stdout": "up 3 days", "stderr": "", "status": 0]])
    let reply = try await asking.value
    #expect(reply == IntentReply(stdout: "up 3 days", stderr: "", status: 0))
  }

  @Test func anErrorIsWhatTheShortcutIsTold() async throws {
    let queue = IntentQueue()
    let asking = Task { try await queue.ask(["kind": "run", "host": "nowhere", "command": "ls"]) }
    while queue.count == 0 { await Task.yield() }
    let id = try #require(queue.take().first?["id"])
    try queue.answer(["id": id, "error": "No host named nowhere."])
    await #expect(throws: IntentFailure.self) { try await asking.value }
    #expect(throws: (any Error).self) { try queue.answer(["value": [:]]) }
  }
}
