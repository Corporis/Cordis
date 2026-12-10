#if os(macOS)
import Foundation
import Testing
@testable import CordisDesktopServices

@Suite("This Mac's name")
struct LocalMachineTests {
  @Test func thisMacIsItsBonjourNameWhateverNetworkItIsOn() {
    #expect(LocalMachine.resolve(bonjour: "RoydeMacBook-Air", kernel: "roydeair.kemi.uu.se")
      == "roydemacbook-air.local")
    #expect(LocalMachine.resolve(bonjour: nil, kernel: "Studio") == "studio")
    #expect(LocalMachine.resolve(bonjour: " ", kernel: "Studio") == "studio")
    #expect(LocalMachine.name.hasSuffix(".local"))
  }
}
#endif
