package expo.modules.spotatuicore

import android.content.Context

/** The JNI surface of libspotatui_mobile.so; the symbols are in mobile/core/src/android.rs. */
object SpotatuiNative {
  init {
    System.loadLibrary("spotatui_mobile")
  }

  @JvmStatic external fun setContext(context: Context)

  @JvmStatic external fun startWithLocale(files: String, cache: String, locale: String): String

  /** A press on the system media controls; the codes are in [CorePlayer]. */
  @JvmStatic external fun command(code: Int, positionMs: Long)
}
