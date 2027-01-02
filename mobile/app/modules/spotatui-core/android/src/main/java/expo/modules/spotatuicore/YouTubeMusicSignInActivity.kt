package expo.modules.spotatuicore

import android.annotation.SuppressLint
import android.app.Activity
import android.content.Intent
import android.graphics.Color
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.webkit.CookieManager
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.Button
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView
import android.widget.Toast

import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import kotlin.concurrent.thread

/**
 * The Google sign-in page in the system web view, with the user agent of that web view.
 * The cookies go from here straight to the core. The result of the activity holds none of them.
 */
class YouTubeMusicSignInActivity : Activity() {
  private val main = Handler(Looper.getMainLooper())
  private lateinit var page: WebView
  private lateinit var address: TextView
  private lateinit var done: Button
  private lateinit var progress: ProgressBar
  private var landedMs = 0L
  private var sending = false
  private var cancelled = false

  private val poll =
    object : Runnable {
      override fun run() {
        look()
        if (!sending) main.postDelayed(this, POLL_MS)
      }
    }

  override fun onCreate(savedInstanceState: Bundle?) {
    super.onCreate(savedInstanceState)
    buildView()
    if (savedInstanceState != null) {
      // The process ended behind this page, and with it the core and the caller of the page.
      val message = "The sign-in was interrupted. Start it again."
      Toast.makeText(applicationContext, message, Toast.LENGTH_LONG).show()
      return end(RESULT_CANCELED)
    }
    SignInStore.clear(applicationContext) {
      if (!isDestroyed) {
        SignInStore.markInUse(applicationContext)
        page.loadUrl(SIGN_IN_URL)
        main.postDelayed(poll, POLL_MS)
      }
    }
  }

  // The app turns the predictive back gesture off, so every back press comes here.
  @Deprecated("Deprecated in Java")
  override fun onBackPressed() {
    if (!sending && page.canGoBack()) page.goBack() else cancel()
  }

  override fun onDestroy() {
    main.removeCallbacks(poll)
    // The launcher icon closes this page too, also while the core waits for the server.
    if (sending) SpotatuiNative.cancelYouTubeMusicSignIn()
    SignInStore.clear(applicationContext)
    page.clearCache(true)
    page.destroy()
    super.onDestroy()
  }

  /** The page does not tell when the sign-in is complete, so the cookies are read on a timer. */
  private fun look() {
    val url = page.url.orEmpty()
    address.text = Uri.parse(url).host.orEmpty()
    val signedIn = isSignedIn()
    done.visibility = if (signedIn) View.VISIBLE else View.INVISIBLE
    landedMs = if (signedIn && LANDINGS.any(url::startsWith)) landedMs + POLL_MS else 0
    if (landedMs >= LANDING_MS) send()
  }

  private fun isSignedIn(): Boolean {
    val names = cookies().split(';').map { it.substringBefore('=').trim() }
    return "LOGIN_INFO" in names && ("SAPISID" in names || "__Secure-3PAPISID" in names)
  }

  private fun cookies() = CookieManager.getInstance().getCookie(MUSIC_URL).orEmpty()

  private fun send() {
    if (sending) return
    sending = true
    val cookies = cookies()
    val userAgent = page.settings.userAgentString
    // An open page would get new cookies, and the server then refuses the ones that the core has.
    page.loadUrl("about:blank")
    page.visibility = View.GONE
    done.visibility = View.INVISIBLE
    progress.visibility = View.VISIBLE
    thread(name = "spotatui-sign-in") {
      val error = runCatching { SpotatuiNative.signInToYouTubeMusic(cookies, userAgent) }.exceptionOrNull()
      runOnUiThread {
        sending = false
        when {
          error == null -> end(RESULT_OK)
          cancelled -> end(RESULT_CANCELED)
          else -> end(RESULT_FAILED, error.message)
        }
      }
    }
  }

  /** The core answers a cancel at once, and [send] then ends this page with what really happened. */
  private fun cancel() {
    if (!sending) return end(RESULT_CANCELED)
    cancelled = true
    SpotatuiNative.cancelYouTubeMusicSignIn()
  }

  private fun end(result: Int, error: String? = null) {
    setResult(result, Intent().putExtra(ERROR, error))
    finish()
  }

  @SuppressLint("SetJavaScriptEnabled")
  private fun buildView() {
    page = WebView(this)
    page.settings.javaScriptEnabled = true
    page.settings.domStorageEnabled = true
    page.webViewClient =
      object : WebViewClient() {
        // A link to another app would leave the sign-in.
        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest) =
          request.url.scheme != "https"

        override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
          if (!sending) end(RESULT_FAILED, "the sign-in page stopped")
          return true
        }
      }
    address =
      TextView(this).apply {
        gravity = Gravity.CENTER
        isSingleLine = true
        setTextColor(Color.WHITE)
      }
    done = barButton("Done") { send() }.apply { visibility = View.INVISIBLE }
    progress = ProgressBar(this).apply { visibility = View.GONE }
    val bar =
      LinearLayout(this).apply {
        gravity = Gravity.CENTER_VERTICAL
        addView(barButton("Cancel") { cancel() })
        addView(address, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        addView(done)
      }
    val content =
      FrameLayout(this).apply {
        addView(page, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
        addView(progress, FrameLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT, Gravity.CENTER))
      }
    val root =
      LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        setBackgroundColor(Color.parseColor(BACKGROUND))
        addView(bar, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        addView(content, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
      }
    WindowCompat.setDecorFitsSystemWindows(window, false)
    ViewCompat.setOnApplyWindowInsetsListener(root) { view, insets ->
      val types =
        WindowInsetsCompat.Type.systemBars() or
          WindowInsetsCompat.Type.displayCutout() or
          WindowInsetsCompat.Type.ime()
      val space = insets.getInsets(types)
      view.setPadding(space.left, space.top, space.right, space.bottom)
      WindowInsetsCompat.CONSUMED
    }
    setContentView(root)
  }

  private fun barButton(label: String, onPress: () -> Unit) =
    Button(this, null, android.R.attr.borderlessButtonStyle).apply {
      text = label
      isAllCaps = false
      setTextColor(Color.parseColor(ACCENT))
      setOnClickListener { onPress() }
    }

  companion object {
    const val RESULT_FAILED = RESULT_FIRST_USER
    const val ERROR = "error"

    private const val SIGN_IN_URL =
      "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fmusic.youtube.com%2F"
    private const val MUSIC_URL = "https://music.youtube.com"

    /** The pages after a sign-in. An account without Premium can land on the second one. */
    private val LANDINGS = listOf("https://music.youtube.com/", "https://www.youtube.com/premium")
    private const val POLL_MS = 1000L

    /** The last cookie arrives with the page itself. */
    private const val LANDING_MS = 3000L

    // `colors.background` and `colors.accent` of src/theme.ts.
    private const val BACKGROUND = "#12131b"
    private const val ACCENT = "#f0a83a"
  }
}
