package expo.modules.spotatuicore

import android.content.Context

/** The JNI surface of libspotatui_mobile.so; the symbols are in mobile/core/src/android.rs. */
object SpotatuiNative {
  init {
    System.loadLibrary("spotatui_mobile")
  }

  @JvmStatic external fun setContext(context: Context)

  @JvmStatic external fun start(files: String, cache: String): String

  /** A press on the system media controls; the codes are in [CorePlayer]. */
  @JvmStatic external fun command(code: Int, positionMs: Long)

  /** Blocks until YouTube Music accepted the cookies, or throws. */
  @JvmStatic external fun signInToYouTubeMusic(cookies: String, userAgent: String)

  /** Makes a [signInToYouTubeMusic] that still waits throw. It does not block. */
  @JvmStatic external fun cancelYouTubeMusicSignIn()
}
