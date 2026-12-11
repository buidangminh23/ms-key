import Foundation
import XCTest
@testable import MSKeyKit

final class MenuBarPositionTests: XCTestCase {
    @MainActor
    func testSeedsRightmostPositionOnlyWhenUnset() throws {
        let suite = "org.mskey.tests.menubar.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let key = "NSStatusItem Preferred Position \(MenuBarController.statusItemAutosaveName)"

        MenuBarController.seedRightmostPosition(defaults: defaults)
        XCTAssertEqual(defaults.double(forKey: key), MenuBarController.rightmostPreferredPosition)

        defaults.set(420.0, forKey: key)
        MenuBarController.seedRightmostPosition(defaults: defaults)
        XCTAssertEqual(defaults.double(forKey: key), 420.0)
    }
}
