// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package org.chromium.chrome.browser.toolbar.top;

import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.drawable.GradientDrawable;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.ViewGroup.LayoutParams;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.PopupWindow;
import android.widget.Switch;
import android.widget.TextView;

import androidx.core.widget.ImageViewCompat;

import org.chromium.build.annotations.NullMarked;
import org.chromium.build.annotations.Nullable;
import org.chromium.chrome.browser.tab.Tab;
import org.chromium.chrome.browser.toolbar.ToolbarDataProvider;
import org.chromium.components.browser_ui.styles.SemanticColorUtils;
import org.chromium.url.GURL;

import java.util.function.Supplier;

/** The Shields button beside the address bar, and the panel it opens. */
@NullMarked
class OxbowShieldsButton {
    private static final int PANEL_WIDTH_DP = 300;

    private final ImageView mButton;
    private final Supplier<ToolbarDataProvider> mPage;

    OxbowShieldsButton(ImageView button, Supplier<ToolbarDataProvider> page) {
        mButton = button;
        mPage = page;
        mButton.setContentDescription("Shields");
        mButton.setOnClickListener(v -> openPanel());
        OxbowShields.start();
    }

    void setTint(@Nullable ColorStateList tint) {
        ImageViewCompat.setImageTintList(mButton, tint);
    }

    private void openPanel() {
        Context context = mButton.getContext();
        GURL url = mPage.get().getCurrentGurl();
        Tab tab = mPage.get().getTab();
        boolean isSite = url.getScheme().equals("https") || url.getScheme().equals("http");

        LinearLayout panel = new LinearLayout(context);
        panel.setOrientation(LinearLayout.VERTICAL);
        panel.setPadding(dp(20), dp(16), dp(20), dp(16));
        GradientDrawable background = new GradientDrawable();
        background.setColor(SemanticColorUtils.getDefaultBgColor(context));
        background.setCornerRadius(dp(16));
        panel.setBackground(background);

        PopupWindow popup =
                new PopupWindow(panel, dp(PANEL_WIDTH_DP), LayoutParams.WRAP_CONTENT, true);
        popup.setElevation(dp(8));

        if (!isSite || tab == null || !OxbowShields.isReady()) {
            panel.addView(text(isSite ? "Shields is starting…" : "Shields", 18, true));
            if (!isSite) panel.addView(text("Shields works on websites.", 14, false));
        } else {
            String site = url.getOrigin().getSpec();
            boolean enabled = OxbowShields.isEnabled(site);

            Switch toggle = new Switch(context);
            toggle.setText(enabled ? "Shields is up" : "Shields is down");
            toggle.setTextSize(TypedValue.COMPLEX_UNIT_SP, 18);
            toggle.setTextColor(SemanticColorUtils.getDefaultTextColor(context));
            toggle.setMinHeight(dp(48));
            toggle.setChecked(enabled);
            toggle.setOnCheckedChangeListener(
                    (view, isChecked) -> {
                        OxbowShields.setEnabled(site, isChecked);
                        popup.dismiss();
                        tab.reload();
                    });
            panel.addView(toggle);
            panel.addView(text(url.getHost(), 14, false));

            if (enabled) {
                TextView blocked = text(String.valueOf(OxbowShields.blockedOn(site)), 40, true);
                blocked.setTextColor(SemanticColorUtils.getDefaultTextColorAccent1(context));
                blocked.setPadding(0, dp(16), 0, 0);
                panel.addView(blocked);
                panel.addView(text("Ads and trackers blocked on this page", 14, true));
            }
            TextView hint =
                    text(
                            enabled
                                    ? "If this site looks broken, try turning Shields off."
                                    : "This site can load ads and trackers.",
                            13,
                            false);
            hint.setPadding(0, dp(16), 0, dp(4));
            panel.addView(hint);
        }
        popup.showAsDropDown(mButton, 0, 0, Gravity.END);
    }

    private TextView text(String value, int size, boolean strong) {
        Context context = mButton.getContext();
        TextView view = new TextView(context);
        view.setText(value);
        view.setTextSize(TypedValue.COMPLEX_UNIT_SP, size);
        view.setTextColor(
                strong
                        ? SemanticColorUtils.getDefaultTextColor(context)
                        : SemanticColorUtils.getDefaultTextColorSecondary(context));
        return view;
    }

    private int dp(int value) {
        return Math.round(value * mButton.getResources().getDisplayMetrics().density);
    }
}
