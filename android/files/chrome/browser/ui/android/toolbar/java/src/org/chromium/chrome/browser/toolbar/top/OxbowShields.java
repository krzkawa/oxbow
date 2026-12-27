// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package org.chromium.chrome.browser.toolbar.top;

import android.content.Context;

import org.chromium.base.ContextUtils;
import org.chromium.base.Log;
import org.chromium.base.task.PostTask;
import org.chromium.base.task.TaskTraits;
import org.chromium.build.annotations.NullMarked;
import org.chromium.build.annotations.UsedByReflection;

import java.io.BufferedInputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;

/** Shields, which is written in Rust: crates/shields-android in Oxbow's repository. */
@NullMarked
@UsedByReflection("liboxbow_shields.so")
final class OxbowShields {
    private static final String TAG = "OxbowShields";
    private static final String[] LISTS = {"easylist.txt", "easyprivacy.txt"};
    private static final String LISTS_URL = "https://easylist.to/easylist/";
    private static final long LIST_MAX_AGE_MS = 4L * 24 * 60 * 60 * 1000;
    private static final int LIST_MAX_BYTES = 32 * 1024 * 1024;

    private static boolean sStarted;
    private static volatile boolean sReady;

    private OxbowShields() {}

    /** Opens Shields and brings the filter lists up to date, both in the background. */
    static void start() {
        if (sStarted) return;
        sStarted = true;
        PostTask.postTask(TaskTraits.USER_VISIBLE_MAY_BLOCK, OxbowShields::open);
        PostTask.postDelayedTask(
                TaskTraits.BEST_EFFORT_MAY_BLOCK, OxbowShields::refreshLists, 10_000);
    }

    /** Whether Shields can be asked about sites yet. */
    static boolean isReady() {
        return sReady;
    }

    static boolean isEnabled(String site) {
        return nativeIsEnabled(site);
    }

    static boolean setEnabled(String site, boolean enabled) {
        return nativeSetEnabled(site, enabled);
    }

    static int blockedOn(String site) {
        return nativeBlockedOn(site);
    }

    private static File directory() {
        Context context = ContextUtils.getApplicationContext();
        return new File(context.getFilesDir(), "oxbow-shields");
    }

    private static void open() {
        try {
            System.loadLibrary("oxbow_shields");
            nativeOpen(directory().getPath());
            sReady = true;
        } catch (UnsatisfiedLinkError e) {
            Log.e(TAG, "Shields is missing from this build", e);
        }
    }

    private static void refreshLists() {
        if (!sReady) return;
        File directory = new File(directory(), "filters");
        directory.mkdirs();
        boolean changed = false;
        for (String name : LISTS) {
            File list = new File(directory, name);
            if (System.currentTimeMillis() - list.lastModified() < LIST_MAX_AGE_MS) continue;
            try {
                download(new URL(LISTS_URL + name), list);
                changed = true;
            } catch (IOException e) {
                // The previous list stays, and the next start tries again.
                Log.w(TAG, "Can't update %s", name, e);
            }
        }
        if (changed) nativeReloadLists();
    }

    private static void download(URL url, File target) throws IOException {
        HttpURLConnection connection = (HttpURLConnection) url.openConnection();
        connection.setConnectTimeout(20_000);
        connection.setReadTimeout(20_000);
        File part = new File(target.getPath() + ".part");
        try (InputStream in = new BufferedInputStream(connection.getInputStream());
                OutputStream out = new FileOutputStream(part)) {
            byte[] buffer = new byte[64 * 1024];
            int total = 0;
            int read;
            while ((read = in.read(buffer)) > 0) {
                // A captive portal answers with a web page; don't replace a list with it.
                if (total == 0
                        && !new String(buffer, 0, read, StandardCharsets.UTF_8)
                                .startsWith("[")) {
                    throw new IOException("Not a filter list");
                }
                total += read;
                if (total > LIST_MAX_BYTES) throw new IOException("Filter list is too big");
                out.write(buffer, 0, read);
            }
        } finally {
            connection.disconnect();
        }
        if (!part.renameTo(target)) throw new IOException("Can't save " + target);
    }

    @UsedByReflection("liboxbow_shields.so")
    private static native void nativeOpen(String directory);

    @UsedByReflection("liboxbow_shields.so")
    private static native void nativeReloadLists();

    @UsedByReflection("liboxbow_shields.so")
    private static native boolean nativeIsEnabled(String site);

    @UsedByReflection("liboxbow_shields.so")
    private static native boolean nativeSetEnabled(String site, boolean enabled);

    @UsedByReflection("liboxbow_shields.so")
    private static native int nativeBlockedOn(String site);
}
