#!/usr/bin/env bash
# Starts an Android emulator on a GitHub machine and runs the given command.
set -euo pipefail
sudo chmod 666 /dev/kvm
export ANDROID_HOME=${ANDROID_HOME:-/usr/local/lib/android/sdk}
export PATH="$ANDROID_HOME/cmdline-tools/latest/bin:$ANDROID_HOME/platform-tools:$ANDROID_HOME/emulator:$PATH"
export ANDROID_AVD_HOME=$HOME/avd
mkdir -p "$ANDROID_AVD_HOME"
image='system-images;android-35;google_apis;x86_64'
for try in 1 2 3; do
  (yes || true) | sdkmanager --install emulator platform-tools "$image" > sdk.log 2>&1 && break
  tail -5 sdk.log
  [ $try -lt 3 ] || exit 1
  sleep 10
done
echo no | avdmanager create avd -n phone -k "$image" -d pixel_6 --force
printf 'hw.ramSize=6144\ndisk.dataPartition.size=8G\n' >> "$ANDROID_AVD_HOME/phone.avd/config.ini"
emulator -avd phone -no-window -no-audio -no-boot-anim -no-snapshot -gpu swiftshader_indirect > emulator.log 2>&1 &
timeout 600 adb wait-for-device shell 'while [ "$(getprop sys.boot_completed)" != 1 ]; do sleep 2; done' || { tail -40 emulator.log; exit 1; }
# adb often drops the first request for root.
for _ in 1 2 3 4 5; do adb root && break; sleep 5; done
sleep 3
timeout 60 adb wait-for-device
adb shell settings put global window_animation_scale 0
adb shell input keyevent 82
"$@"
