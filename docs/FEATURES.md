# Feature roadmap and verification status

This page separates the KitBridge features that are implemented in the current development work from features that still need device-specific validation or Apple system extensions.

## Phone-controlled Mac

### Lock Mac from Android

The Android app can send an encrypted lock request through the paired connection. The Mac validates that immediate password protection is enabled before requesting the system lock action. A live phone-to-Mac test is still required on each supported macOS release.

### Mac lock-state notifications

The Mac reports lock and unlock state back to the paired phone. The Android app can show a high-priority alert and provide explicit actions for a user-confirmed unlock or a defensive re-lock.

## Phone media in KitBridge

### Camera preview

The Android Camera & Mic screen can start a CameraX preview and send JPEG frames through the encrypted pairing. The Mac displays the latest decoded frame inside KitBridge.

### Microphone level

The Android app can capture microphone PCM chunks while the media session is active. The Mac computes and displays a live level meter.

These streams remain inside KitBridge. They are not yet exposed as a FaceTime/Zoom camera or a system-wide macOS microphone. Those integrations require separately signed Core Media I/O and AudioDriverKit extensions.

## Verification matrix

| Feature | Code status | Required follow-up |
|---|---|---|
| Lock Mac from Android | Implemented | Verify on a paired Mac with immediate password protection enabled |
| Lock-state alerts | Implemented | Verify lock/unlock notification actions while connected and after reconnect |
| Camera preview | Implemented in KitBridge | Grant camera permission and test front/rear camera, quality, stop, and reconnect |
| Microphone level | Implemented in KitBridge | Grant microphone permission and verify level updates and stop behavior |
| FaceTime/Zoom camera | Not implemented | Add and sign a Core Media I/O Camera Extension |
| System microphone | Not implemented | Add and sign an AudioDriverKit virtual input device |

Please update the verification status with a device and macOS/Android version when testing a row.
