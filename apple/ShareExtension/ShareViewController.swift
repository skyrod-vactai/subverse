#if os(iOS)
import UIKit

/// Zero-Rust Share Extension shell (Milestone 6 wires full App Group ShareInbox staging).
final class ShareViewController: UIViewController {
    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        extensionContext?.completeRequest(returningItems: nil)
    }
}
#endif
