import SwiftUI

struct ImageViewBlockView: View {
    let resourceId: String
    let alt: String
    let caption: String?
    let blobURL: URL?

    private var aspectRatio: CGFloat {
        MediaAssetCache.shared.asset(for: blobURL)?.aspectRatio ?? (16.0 / 10.0)
    }

    private var accessibilityText: String {
        if !alt.isEmpty {
            return alt
        }
        if let caption, !caption.isEmpty {
            return caption
        }
        return ""
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ResourceImageView(
                fileURL: blobURL,
                fallbackAspectRatio: aspectRatio,
                accessibilityId: "content-image-\(resourceId)"
            )
            .aspectRatio(aspectRatio, contentMode: .fit)
            .frame(maxWidth: .infinity)
            .background(ReinforceTheme.subtle.opacity(0.3))
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            .accessibilityLabel(accessibilityText)
            .accessibilityHidden(accessibilityText.isEmpty)
            if let caption, !caption.isEmpty {
                Text(caption)
                    .font(.caption)
                    .foregroundStyle(ReinforceTheme.inkMuted)
                    .frame(maxWidth: .infinity, alignment: .center)
            }
        }
    }
}
