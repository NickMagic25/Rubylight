// Fixed shortcuts plus optional local cover thumbnails. No host names or game titles
// cross the App Group boundary. Missing shared storage leaves the fixed shortcuts intact.
import Foundation
import TVServices

// Info.plist names this class as NSExtensionPrincipalClass; a different name fails silently.
@objc(NightjarTopShelfProvider)
final class NightjarTopShelfProvider: TVTopShelfContentProvider {
    private static let cards = [
        (title: "Continue", art: "continue", link: "rubylight://nightjar/continue"),
        (title: "Games", art: "games", link: "rubylight://nightjar/games"),
        (title: "PCs", art: "pcs", link: "rubylight://nightjar/pcs"),
    ]

    override func loadTopShelfContent(completionHandler: @escaping (TVTopShelfContent?) -> Void) {
        completionHandler(shortcuts())
    }

    private func shortcuts() -> TVTopShelfContent? {
        let bundle = Bundle(for: NightjarTopShelfProvider.self)
        let missing = "\u{1}"
        var items: [TVTopShelfSectionedItem] = []
        for card in Self.cards {
            let title = bundle.localizedString(forKey: card.title, value: missing, table: nil)
            guard title != missing,
                  let small = bundle.url(forResource: "\(card.art)-1x", withExtension: "png"),
                  let large = bundle.url(forResource: "\(card.art)-2x", withExtension: "png"),
                  let link = URL(string: card.link)
            else { return nil }
            let item = TVTopShelfSectionedItem(identifier: card.art)
            item.title = title
            item.imageShape = .square
            item.setImageURL(small, for: .screenScale1x)
            item.setImageURL(large, for: .screenScale2x)
            item.displayAction = TVTopShelfAction(url: link)
            items.append(item)
        }
        var sections = [TVTopShelfItemCollection(items: items)]
        let pins = favourites(in: bundle)
        if !pins.isEmpty {
            sections.insert(TVTopShelfItemCollection(items: pins), at: 0)
        }
        return TVTopShelfSectionedContent(sections: sections)
    }

    private func favourites(in bundle: Bundle) -> [TVTopShelfSectionedItem] {
        guard let group = bundle.object(forInfoDictionaryKey: "NightjarShelfGroup") as? String,
              group.hasPrefix("group."),
              let root = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: group)
        else { return [] }
        let folder = root.appendingPathComponent("Library/Caches/NightjarShelf")
        guard let files = try? FileManager.default.contentsOfDirectory(atPath: folder.path)
        else { return [] }
        var result: [TVTopShelfSectionedItem] = []
        for name in files.sorted() {
            guard name.range(of: #"^[0-2]-[0-9a-f]{16}-[0-9]{1,39}\.jpg$"#, options: .regularExpression) != nil
            else { continue }
            let token = name.split(separator: "-")[1]
            let image = folder.appendingPathComponent(name)
            guard let link = URL(string: "rubylight://nightjar/favourite/\(token)"),
                  (try? image.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey])).map({
                      $0.isRegularFile == true && $0.isSymbolicLink != true
                  }) == true else { continue }
            let item = TVTopShelfSectionedItem(identifier: name)
            item.imageShape = .poster
            item.setImageURL(image, for: .screenScale1x)
            item.setImageURL(image, for: .screenScale2x)
            item.displayAction = TVTopShelfAction(url: link)
            result.append(item)
            if result.count == 3 { break }
        }
        return result
    }
}
