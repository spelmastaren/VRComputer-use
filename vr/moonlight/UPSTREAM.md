# Moonlight streaming core

Copied from [moonlight-android](https://github.com/moonlight-stream/moonlight-android) at commit
`10ce79fc844d15c387bc2e2fbd8750ec5d602c5f` (GPLv3, see `LICENSE.txt`), with
moonlight-common-c `97dd7dd`, enet `dc2b340` and nanors `5438d0e`.

Only the connection, pairing, decoder and audio code is here. Changes from upstream:

- `binding/video/MediaCodecDecoderRenderer.java`: takes a `Context` and a `Surface` instead of an
  `Activity` and a `SurfaceHolder`, so it can run in a service.
- `preferences/PreferenceConfiguration.java` and `utils/UiHelper.java`: small replacements that hold
  only what the decoder reads.
- `res/values/strings.xml`: only the strings the decoder refers to.
- `jni/moonlight-core/Android.mk`, `jni/Application.mk`: task name in the error text, Android 10 minimum.

The prebuilt opus, openssl and expat libraries are downloaded by `:moonlight:setupDeps` and checked
against a fixed SHA-256.
