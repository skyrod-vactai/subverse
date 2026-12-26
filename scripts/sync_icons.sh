#!/usr/bin/env bash
set -euo pipefail

# Single-source icon sync across Apple, Android, and Desktop:
#   Canonical source: assets/app_icon.png
#   - Apple:   apple/App/Assets.xcassets/AppIcon.appiconset/AppIcon.png (symlink -> ../../../../assets/app_icon.png)
#   - Desktop: desktop/src/main.rs (compile-time include_bytes!("../../assets/app_icon.png"))
#   - Android: ic_launcher-playstore.png, ic_launcher_background.xml, and res/mipmap-*/ic_launcher*.png
#
# Replacing assets/app_icon.png and running this script (or sync_apple.sh / sync_android.sh)
# normalizes assets/app_icon.png to 1024x1024 opaque RGB (required by App Store Connect)
# and regenerates all Android launcher assets automatically.

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MASTER_ICON="${REPO_ROOT}/assets/app_icon.png"
ANDROID_MAIN="${REPO_ROOT}/android/app/src/main"

if [ ! -f "${MASTER_ICON}" ]; then
  echo "Error: master icon not found at ${MASTER_ICON}" >&2
  exit 1
fi

# Ensure Apple asset catalog symlink points to ../../assets/app_icon.png
APPLE_ICONSET="${REPO_ROOT}/apple/App/Assets.xcassets/AppIcon.appiconset"
mkdir -p "${APPLE_ICONSET}"
ln -snf ../../../../assets/app_icon.png "${APPLE_ICONSET}/AppIcon.png"

if ! command -v java >/dev/null 2>&1; then
  echo "==> Warning: 'java' not found on PATH; skipping Android mipmap generation." >&2
  exit 0
fi

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/subverse_icon_sync.XXXXXX")"
trap 'rm -rf "${TMP_DIR}"' EXIT

cat > "${TMP_DIR}/SyncIcons.java" <<'JAVA'
import java.awt.AlphaComposite;
import java.awt.Color;
import java.awt.Graphics2D;
import java.awt.RenderingHints;
import java.awt.geom.Ellipse2D;
import java.awt.geom.RoundRectangle2D;
import java.awt.image.BufferedImage;
import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import javax.imageio.ImageIO;

public class SyncIcons {
    private static Graphics2D configureHq(Graphics2D g) {
        g.setRenderingHint(RenderingHints.KEY_INTERPOLATION, RenderingHints.VALUE_INTERPOLATION_BICUBIC);
        g.setRenderingHint(RenderingHints.KEY_RENDERING, RenderingHints.VALUE_RENDER_QUALITY);
        g.setRenderingHint(RenderingHints.KEY_ANTIALIASING, RenderingHints.VALUE_ANTIALIAS_ON);
        return g;
    }

    public static void main(String[] args) throws Exception {
        File masterFile = new File(args[0]);
        File androidMain = new File(args[1]);

        BufferedImage raw = ImageIO.read(masterFile);
        if (raw == null) {
            throw new IllegalArgumentException("Could not decode PNG/JPEG image: " + masterFile);
        }

        // Sample top-left pixel (composited over black if translucent) for background fill.
        int argb0 = raw.getRGB(0, 0);
        int a0 = (argb0 >>> 24) & 0xff;
        int r0 = (((argb0 >>> 16) & 0xff) * a0) / 255;
        int g0 = (((argb0 >>> 8) & 0xff) * a0) / 255;
        int b0 = ((argb0 & 0xff) * a0) / 255;
        Color bgColor = new Color(r0, g0, b0);

        // 1. Normalize assets/app_icon.png in-place if not 1024x1024 opaque 24-bit RGB
        //    (App Store Connect rejects AppIcon PNGs containing an alpha channel).
        BufferedImage master1024 = new BufferedImage(1024, 1024, BufferedImage.TYPE_INT_RGB);
        Graphics2D gm = configureHq(master1024.createGraphics());
        gm.setColor(bgColor);
        gm.fillRect(0, 0, 1024, 1024);
        gm.drawImage(raw, 0, 0, 1024, 1024, null);
        gm.dispose();

        if (raw.getWidth() != 1024 || raw.getHeight() != 1024 || raw.getColorModel().hasAlpha()) {
            ImageIO.write(master1024, "png", masterFile);
        }

        if (!androidMain.isDirectory()) {
            return;
        }

        // 2. Write Play Store 512x512 icon
        BufferedImage play512 = new BufferedImage(512, 512, BufferedImage.TYPE_INT_RGB);
        Graphics2D gp = configureHq(play512.createGraphics());
        gp.drawImage(master1024, 0, 0, 512, 512, null);
        gp.dispose();
        ImageIO.write(play512, "png", new File(androidMain, "ic_launcher-playstore.png"));

        // 3. Update ic_launcher_background.xml to match master icon background color
        String hexBg = String.format("#%02X%02X%02X", r0, g0, b0);
        File bgXml = new File(androidMain, "res/values/ic_launcher_background.xml");
        bgXml.getParentFile().mkdirs();
        String xml = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n"
            + "<resources>\n"
            + "    <color name=\"ic_launcher_background\">" + hexBg + "</color>\n"
            + "</resources>\n";
        Files.writeString(bgXml.toPath(), xml, StandardCharsets.UTF_8);

        // 4. Generate Android mipmap densities (legacy 48dp, round 48dp, adaptive foreground 108dp w/ 72dp safe zone)
        String[] densities = {"mdpi", "hdpi", "xhdpi", "xxhdpi", "xxxhdpi"};
        int[] legacySizes = {48, 72, 96, 144, 192};
        int[] fgSizes = {108, 162, 216, 324, 432};

        for (int i = 0; i < densities.length; i++) {
            File dir = new File(androidMain, "res/mipmap-" + densities[i]);
            dir.mkdirs();

            // Remove old .webp variants so AAPT2 never sees duplicate resource names.
            for (String stale : new String[]{"ic_launcher.webp", "ic_launcher_round.webp", "ic_launcher_foreground.webp"}) {
                File f = new File(dir, stale);
                if (f.exists()) {
                    f.delete();
                }
            }

            int fg = fgSizes[i];
            int safe = Math.round(fg * (72.0f / 108.0f));
            int inset = (fg - safe) / 2;
            BufferedImage fgImg = new BufferedImage(fg, fg, BufferedImage.TYPE_INT_ARGB);
            Graphics2D gfg = configureHq(fgImg.createGraphics());
            gfg.setColor(bgColor);
            gfg.fillRect(0, 0, fg, fg);
            gfg.drawImage(master1024, inset, inset, safe, safe, null);
            gfg.dispose();
            ImageIO.write(fgImg, "png", new File(dir, "ic_launcher_foreground.png"));

            int sz = legacySizes[i];
            int pad = Math.max(1, Math.round(sz * (4.0f / 48.0f)));
            int inner = sz - 2 * pad;
            float arc = inner * 0.22f;

            BufferedImage sqImg = new BufferedImage(sz, sz, BufferedImage.TYPE_INT_ARGB);
            Graphics2D gsq = configureHq(sqImg.createGraphics());
            gsq.setClip(new RoundRectangle2D.Float(pad, pad, inner, inner, arc, arc));
            gsq.setColor(bgColor);
            gsq.fillRect(pad, pad, inner, inner);
            gsq.drawImage(master1024, pad, pad, inner, inner, null);
            gsq.dispose();
            ImageIO.write(sqImg, "png", new File(dir, "ic_launcher.png"));

            int rPad = Math.max(1, Math.round(sz * (2.0f / 48.0f)));
            int rInner = sz - 2 * rPad;
            BufferedImage rdImg = new BufferedImage(sz, sz, BufferedImage.TYPE_INT_ARGB);
            Graphics2D grd = configureHq(rdImg.createGraphics());
            grd.setClip(new Ellipse2D.Float(rPad, rPad, rInner, rInner));
            grd.setColor(bgColor);
            grd.fillRect(rPad, rPad, rInner, rInner);
            int artPad = rPad + Math.round(rInner * 0.08f);
            int artInner = sz - 2 * artPad;
            grd.drawImage(master1024, artPad, artPad, artInner, artInner, null);
            grd.dispose();
            ImageIO.write(rdImg, "png", new File(dir, "ic_launcher_round.png"));
        }
    }
}
JAVA

java "${TMP_DIR}/SyncIcons.java" "${MASTER_ICON}" "${ANDROID_MAIN}"
echo "==> Synced app icons from ${MASTER_ICON} (Apple symlink + Android mipmaps + Play Store icon)."
