package app.lyricom;

import android.app.NativeActivity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.ContentResolver;
import android.content.ContentValues;
import android.content.Intent;
import android.database.Cursor;
import android.graphics.Insets;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.view.View;
import android.view.WindowInsets;
import android.provider.MediaStore;
import android.provider.OpenableColumns;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;

/**
 * NativeActivity plus the few Android services the Rust code cannot reach on its own:
 * the clipboard, the system file picker and the gallery. Rust calls these methods through JNI.
 */
public class LyricomActivity extends NativeActivity {
    private static final int PICK = 4201;

    /** Copied file paths after a pick, joined by '\n'; "" when cancelled; null while waiting. */
    private volatile String picked;

    /** System bars and soft keyboard in pixels: "left,top,right,bottom,keyboard". */
    private volatile String insets = "0,0,0,0,0";

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        View decor = getWindow().getDecorView();
        decor.setOnApplyWindowInsetsListener((v, in) -> {
            if (Build.VERSION.SDK_INT >= 30) {
                Insets bars = in.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
                Insets ime = in.getInsets(WindowInsets.Type.ime());
                insets = bars.left + "," + bars.top + "," + bars.right + "," + bars.bottom + "," + ime.bottom;
            } else {
                // before Android 11 the keyboard is part of the system window insets
                int bottom = in.getStableInsetBottom();
                insets = in.getSystemWindowInsetLeft() + "," + in.getStableInsetTop() + "," + in.getSystemWindowInsetRight() + ","
                        + bottom + "," + Math.max(0, in.getSystemWindowInsetBottom() - bottom);
            }
            return v.onApplyWindowInsets(in);
        });
    }

    /** What the status bar, navigation bar and soft keyboard cover, as "left,top,right,bottom,keyboard". */
    public String insets() {
        return insets;
    }

    public String pasteText() {
        ClipboardManager cm = (ClipboardManager) getSystemService(CLIPBOARD_SERVICE);
        if (cm == null || !cm.hasPrimaryClip()) return "";
        ClipData clip = cm.getPrimaryClip();
        if (clip == null || clip.getItemCount() == 0) return "";
        CharSequence text = clip.getItemAt(0).coerceToText(this);
        return text == null ? "" : text.toString();
    }

    public void copyText(String text) {
        ClipboardManager cm = (ClipboardManager) getSystemService(CLIPBOARD_SERVICE);
        if (cm != null) cm.setPrimaryClip(ClipData.newPlainText("Lyricom", text));
    }

    /**
     * Opens the system picker. `mime` is like "audio/*", or several joined by ','; the result
     * arrives through takePicked().
     */
    public void pickFiles(String mime, boolean multiple) {
        picked = null;
        Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        i.addCategory(Intent.CATEGORY_OPENABLE);
        if (mime.contains(",")) {
            i.setType("*/*");
            i.putExtra(Intent.EXTRA_MIME_TYPES, mime.split(","));
        } else {
            i.setType(mime);
        }
        i.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, multiple);
        startActivityForResult(i, PICK);
    }

    /** Returns null while the picker is open, then the result once. */
    public String takePicked() {
        String p = picked;
        if (p != null) picked = null;
        return p;
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode != PICK) return;
        if (resultCode != RESULT_OK || data == null) {
            picked = "";
            return;
        }
        new Thread(() -> {
            StringBuilder out = new StringBuilder();
            try {
                if (data.getClipData() != null) {
                    ClipData c = data.getClipData();
                    for (int k = 0; k < c.getItemCount(); k++) append(out, copyToCache(c.getItemAt(k).getUri()));
                } else if (data.getData() != null) {
                    append(out, copyToCache(data.getData()));
                }
            } catch (Exception e) {
                android.util.Log.e("Lyricom", "pick failed", e);
            }
            picked = out.toString();
        }).start();
    }

    private static void append(StringBuilder sb, String path) {
        if (sb.length() > 0) sb.append('\n');
        sb.append(path);
    }

    /** Content URIs are not file paths, so the picked file is copied into the app's own storage. */
    private String copyToCache(Uri uri) throws Exception {
        String name = "file";
        try (Cursor c = getContentResolver().query(uri, new String[] {OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (c != null && c.moveToFirst() && !c.isNull(0)) name = c.getString(0);
        }
        name = name.replaceAll("[\\\\/:*?\"<>|]", "_");
        // a folder per pick keeps the original name, which titles the project ("Artist - Title.mp3")
        File dir = new File(new File(getFilesDir(), "imported"), Long.toString(System.nanoTime()));
        dir.mkdirs();
        File out = new File(dir, name);
        try (InputStream in = getContentResolver().openInputStream(uri); OutputStream os = new FileOutputStream(out)) {
            copy(in, os);
        }
        return out.getAbsolutePath();
    }

    private static void copy(InputStream in, OutputStream out) throws Exception {
        byte[] buf = new byte[1 << 16];
        int n;
        while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
    }

    /**
     * Copies a finished file into the shared gallery folder (Movies/Lyricom or Pictures/Lyricom).
     * Returns the new content:// URI, or "ERR:" and a message.
     */
    public String saveToGallery(String path, String mime, String displayName) {
        try {
            boolean video = mime.startsWith("video/");
            boolean audio = mime.startsWith("audio/");
            ContentValues v = new ContentValues();
            v.put(MediaStore.MediaColumns.DISPLAY_NAME, displayName);
            v.put(MediaStore.MediaColumns.MIME_TYPE, mime);
            Uri base = video ? MediaStore.Video.Media.EXTERNAL_CONTENT_URI
                    : audio ? MediaStore.Audio.Media.EXTERNAL_CONTENT_URI : MediaStore.Images.Media.EXTERNAL_CONTENT_URI;
            if (Build.VERSION.SDK_INT >= 29) {
                v.put(MediaStore.MediaColumns.RELATIVE_PATH, (video ? "Movies" : audio ? "Music" : "Pictures") + "/Lyricom");
                v.put(MediaStore.MediaColumns.IS_PENDING, 1);
            }
            ContentResolver r = getContentResolver();
            Uri item = r.insert(base, v);
            if (item == null) return "ERR:Could not create the gallery entry.";
            try (InputStream in = new FileInputStream(path); OutputStream out = r.openOutputStream(item)) {
                copy(in, out);
            }
            if (Build.VERSION.SDK_INT >= 29) {
                ContentValues done = new ContentValues();
                done.put(MediaStore.MediaColumns.IS_PENDING, 0);
                r.update(item, done, null, null);
            }
            return item.toString();
        } catch (Exception e) {
            return "ERR:" + e;
        }
    }

    /**
     * Copies a file (a project backup) into Downloads/Lyricom. Returns the new content:// URI, or
     * "ERR:" and a message. Android 9 and older have no MediaStore Downloads; the file is copied
     * into the public Download folder instead, which needs the storage permission there.
     */
    public String saveToDownloads(String path, String mime, String displayName) {
        try {
            if (Build.VERSION.SDK_INT >= 29) {
                ContentValues v = new ContentValues();
                v.put(MediaStore.MediaColumns.DISPLAY_NAME, displayName);
                v.put(MediaStore.MediaColumns.MIME_TYPE, mime);
                v.put(MediaStore.MediaColumns.RELATIVE_PATH, "Download/Lyricom");
                v.put(MediaStore.MediaColumns.IS_PENDING, 1);
                ContentResolver r = getContentResolver();
                Uri item = r.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, v);
                if (item == null) return "ERR:Could not create the file in Downloads.";
                try (InputStream in = new FileInputStream(path); OutputStream out = r.openOutputStream(item)) {
                    copy(in, out);
                }
                ContentValues done = new ContentValues();
                done.put(MediaStore.MediaColumns.IS_PENDING, 0);
                r.update(item, done, null, null);
                return item.toString();
            }
            File dir = new File(android.os.Environment.getExternalStoragePublicDirectory(android.os.Environment.DIRECTORY_DOWNLOADS), "Lyricom");
            dir.mkdirs();
            File out = new File(dir, displayName);
            try (InputStream in = new FileInputStream(path); OutputStream os = new FileOutputStream(out)) {
                copy(in, os);
            }
            return Uri.fromFile(out).toString();
        } catch (Exception e) {
            return "ERR:" + e;
        }
    }

    /** Opens the Android share sheet (TikTok, WhatsApp, ...) for a URI returned by saveToGallery. */
    public void shareUri(String uriText, String mime) {
        try {
            Uri uri = Uri.parse(uriText);
            Intent i = new Intent(Intent.ACTION_SEND);
            i.setType(mime);
            i.putExtra(Intent.EXTRA_STREAM, uri);
            i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            startActivity(Intent.createChooser(i, "Share"));
        } catch (Exception e) {
            android.util.Log.e("Lyricom", "share failed", e);
        }
    }

    public String filesDir() {
        return getFilesDir().getAbsolutePath();
    }
}
