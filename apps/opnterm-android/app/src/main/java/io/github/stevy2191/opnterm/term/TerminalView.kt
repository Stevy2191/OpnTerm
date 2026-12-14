// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.term

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Typeface
import android.text.InputType
import android.util.TypedValue
import android.view.GestureDetector
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import uniffi.opnterm_mobile.KeyCode
import uniffi.opnterm_mobile.Screen
import uniffi.opnterm_mobile.Session
import kotlin.math.abs
import kotlin.math.floor
import kotlin.math.roundToInt

/**
 * Draws a session's screen (kept by the Rust emulator) on a cell grid and
 * sends keys back. Text from the soft keyboard arrives through
 * [onCreateInputConnection]; hardware keys through [onKeyDown].
 */
@SuppressLint("ViewConstructor")
class TerminalView(context: Context) : View(context) {
    var session: Session? = null
        set(value) {
            field = value
            sendSize()
            refresh()
        }

    /** One-shot modifiers from the extra-keys row; cleared after one key. */
    var modifiers: Modifiers = Modifiers.NONE
    var onModifiersUsed: () -> Unit = {}
    var onGridSize: (cols: Int, rows: Int) -> Unit = { _, _ -> }
    var onLongPress: () -> Unit = {}

    private var screen: Screen? = null
    private var fontSizeSp = 12f
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        typeface = Typeface.MONOSPACE
    }
    private val bgPaint = Paint()
    private var cellW = 1f
    private var cellH = 1f
    private var baseline = 0f
    private var cols = 80
    private var rows = 24
    private var scrollRemainder = 0f

    init {
        isFocusable = true
        isFocusableInTouchMode = true
        applyFont()
    }

    /** Fetches the latest screen from Rust and redraws. Main thread only. */
    fun refresh() {
        screen = session?.screen()
        invalidate()
    }

    fun showKeyboard() {
        requestFocus()
        val imm = context.getSystemService(InputMethodManager::class.java)
        imm.showSoftInput(this, InputMethodManager.SHOW_IMPLICIT)
    }

    fun hideKeyboard() {
        val imm = context.getSystemService(InputMethodManager::class.java)
        imm.hideSoftInputFromWindow(windowToken, 0)
    }

    private fun applyFont() {
        paint.textSize = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, fontSizeSp, resources.displayMetrics)
        val fm = paint.fontMetrics
        cellW = paint.measureText("M")
        cellH = (fm.descent - fm.ascent + fm.leading).coerceAtLeast(1f)
        baseline = -fm.ascent
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        sendSize()
    }

    private fun sendSize() {
        if (width == 0 || height == 0) return
        val c = floor(width / cellW).toInt().coerceAtLeast(10)
        val r = floor(height / cellH).toInt().coerceAtLeast(3)
        if (c != cols || r != rows || session != null) {
            cols = c
            rows = r
            session?.resize(c.toUShort(), r.toUShort())
            onGridSize(c, r)
        }
    }

    override fun onDraw(canvas: Canvas) {
        val s = screen
        // Stay inside the view: hosted in Compose the canvas is not clipped
        // to it, and drawColor() painted over the title bar above.
        canvas.clipRect(0f, 0f, width.toFloat(), height.toFloat())
        bgPaint.color = if (s != null) OPAQUE or s.bg.toInt() else DEFAULT_BG
        canvas.drawRect(0f, 0f, width.toFloat(), height.toFloat(), bgPaint)
        if (s == null) return
        for ((y, line) in s.lines.withIndex()) {
            val top = y * cellH
            for (run in line.runs) {
                val x = run.col.toFloat() * cellW
                bgPaint.color = OPAQUE or run.bg.toInt()
                canvas.drawRect(x, top, x + run.cells.toFloat() * cellW, top + cellH, bgPaint)
                paint.color = OPAQUE or run.fg.toInt()
                paint.isFakeBoldText = run.bold
                paint.textSkewX = if (run.italic) -0.2f else 0f
                paint.isUnderlineText = run.underline
                val text = run.text
                if (text.isBlank()) continue
                if (text.all { it.code < 0x7f }) {
                    canvas.drawText(text, x, top + baseline, paint)
                } else {
                    // Non-ASCII: place each cell's character on its cell, so
                    // fallback fonts with other widths can't shift the line.
                    var cx = x
                    val step = if (run.cells.toInt() == 2 && text.codePointCount(0, text.length) == 1) 0f else cellW
                    var i = 0
                    while (i < text.length) {
                        val cp = text.codePointAt(i)
                        val n = Character.charCount(cp)
                        if (Character.getType(cp) == Character.NON_SPACING_MARK.toInt() && i > 0) {
                            canvas.drawText(text, i, i + n, cx - cellW, top + baseline, paint)
                        } else {
                            canvas.drawText(text, i, i + n, cx, top + baseline, paint)
                            cx += step
                        }
                        i += n
                    }
                }
            }
        }
        paint.isUnderlineText = false
        paint.textSkewX = 0f
        paint.isFakeBoldText = false
        // Cursor: an outlined block when the view isn't focused.
        val row = s.cursorRow ?: return
        val x = s.cursorCol.toFloat() * cellW
        val top = row.toFloat() * cellH
        bgPaint.color = OPAQUE or s.cursor.toInt()
        if (hasFocus()) {
            bgPaint.style = Paint.Style.FILL
            bgPaint.alpha = 0x99
        } else {
            bgPaint.style = Paint.Style.STROKE
            bgPaint.strokeWidth = 2f
        }
        canvas.drawRect(x, top, x + cellW, top + cellH, bgPaint)
        bgPaint.style = Paint.Style.FILL
        bgPaint.alpha = 0xff
    }

    // ----- touch -----

    private val gestures = GestureDetector(
        context,
        object : GestureDetector.SimpleOnGestureListener() {
            override fun onDown(e: MotionEvent) = true

            override fun onSingleTapUp(e: MotionEvent): Boolean {
                showKeyboard()
                return true
            }

            override fun onScroll(e1: MotionEvent?, e2: MotionEvent, dx: Float, dy: Float): Boolean {
                // Finger down = see older output = scroll back.
                scrollRemainder -= dy
                val lines = (scrollRemainder / cellH).toInt()
                if (lines != 0) {
                    scrollRemainder -= lines * cellH
                    session?.scroll(lines)
                    refresh()
                }
                return true
            }

            override fun onLongPress(e: MotionEvent) {
                performLongClick()
                onLongPress()
            }
        },
    )

    private val scale = ScaleGestureDetector(
        context,
        object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
            override fun onScale(d: ScaleGestureDetector): Boolean {
                val next = (fontSizeSp * d.scaleFactor).coerceIn(7f, 28f)
                if (abs(next - fontSizeSp) > 0.05f) {
                    fontSizeSp = next
                    applyFont()
                    sendSize()
                    refresh()
                }
                return true
            }
        },
    )

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(event: MotionEvent): Boolean {
        scale.onTouchEvent(event)
        if (!scale.isInProgress) gestures.onTouchEvent(event)
        return true
    }

    // ----- keyboard -----

    override fun onCheckIsTextEditor() = true

    /**
     * The cursor's cell, not the whole view. When the keyboard opens,
     * Android pans the window to keep the focused rectangle visible; with
     * the whole (tall) terminal as that rectangle it pushed the title bar
     * (Back, Snippets, menu) off the top of the screen.
     */
    override fun getFocusedRect(r: android.graphics.Rect) {
        val s = screen
        val row = s?.cursorRow
        if (s == null || row == null) {
            r.set(0, height - cellH.toInt(), width, height)
            return
        }
        val x = (s.cursorCol.toFloat() * cellW).toInt()
        val y = (row.toFloat() * cellH).toInt()
        r.set(x, y, x + cellW.toInt().coerceAtLeast(1), y + cellH.toInt().coerceAtLeast(1))
    }

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection {
        // No suggestions, no autocorrect, no fullscreen editor: a terminal
        // wants every key as it is typed.
        outAttrs.inputType = InputType.TYPE_CLASS_TEXT or
            InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD or
            InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI or
            EditorInfo.IME_FLAG_NO_FULLSCREEN or
            EditorInfo.IME_ACTION_NONE
        return object : BaseInputConnection(this, false) {
            override fun commitText(text: CharSequence, newCursorPosition: Int): Boolean {
                typeText(text.toString())
                return true
            }

            override fun setComposingText(text: CharSequence, newCursorPosition: Int): Boolean {
                // Keyboards that compose despite the flags: send on commit.
                return true
            }

            override fun finishComposingText(): Boolean = true

            override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
                repeat(beforeLength.coerceAtLeast(1)) { key(KeyCode.Backspace) }
                return true
            }

            override fun sendKeyEvent(event: KeyEvent): Boolean {
                if (event.action == KeyEvent.ACTION_DOWN) onKeyDown(event.keyCode, event)
                return true
            }
        }
    }

    /** Text typed on the keyboard, with the extra-keys row's Ctrl/Alt. */
    fun typeText(text: String) {
        val s = session ?: return
        val m = modifiers
        if ((m.ctrl || m.alt) && text.codePointCount(0, text.length) == 1) {
            s.sendKey(KeyCode.Char(text), m.ctrl, m.alt, false)
            consumeModifiers()
        } else {
            s.sendText(text)
        }
    }

    /** Set while a kept tab shows "Session ended": Enter calls it instead of typing. */
    var onEnterWhileClosed: (() -> Unit)? = null

    /** A special key, with the extra-keys row's modifiers. */
    fun key(code: KeyCode, ctrl: Boolean = false, alt: Boolean = false, shift: Boolean = false) {
        // A kept tab whose shell exited: Enter reconnects.
        onEnterWhileClosed?.let { if (code == KeyCode.Enter) { it(); return } }
        val m = modifiers
        session?.sendKey(code, ctrl || m.ctrl, alt || m.alt, shift)
        if (m != Modifiers.NONE) consumeModifiers()
    }

    private fun consumeModifiers() {
        if (!modifiers.locked) {
            modifiers = Modifiers.NONE
            onModifiersUsed()
        }
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean {
        if (keyCode == KeyEvent.KEYCODE_BACK) return super.onKeyDown(keyCode, event)
        val ctrl = event.isCtrlPressed
        val alt = event.isAltPressed
        val shift = event.isShiftPressed
        val special = when (keyCode) {
            KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> KeyCode.Enter
            KeyEvent.KEYCODE_DEL -> KeyCode.Backspace
            KeyEvent.KEYCODE_FORWARD_DEL -> KeyCode.Delete
            KeyEvent.KEYCODE_TAB -> KeyCode.Tab
            KeyEvent.KEYCODE_ESCAPE -> KeyCode.Escape
            KeyEvent.KEYCODE_DPAD_UP -> KeyCode.Up
            KeyEvent.KEYCODE_DPAD_DOWN -> KeyCode.Down
            KeyEvent.KEYCODE_DPAD_LEFT -> KeyCode.Left
            KeyEvent.KEYCODE_DPAD_RIGHT -> KeyCode.Right
            KeyEvent.KEYCODE_MOVE_HOME -> KeyCode.Home
            KeyEvent.KEYCODE_MOVE_END -> KeyCode.End
            KeyEvent.KEYCODE_PAGE_UP -> KeyCode.PageUp
            KeyEvent.KEYCODE_PAGE_DOWN -> KeyCode.PageDown
            KeyEvent.KEYCODE_INSERT -> KeyCode.Insert
            in KeyEvent.KEYCODE_F1..KeyEvent.KEYCODE_F12 ->
                KeyCode.F((keyCode - KeyEvent.KEYCODE_F1 + 1).toUByte())
            else -> null
        }
        if (special != null) {
            key(special, ctrl, alt, shift)
            return true
        }
        // Printable keys from a hardware keyboard.
        val base = event.getUnicodeChar(event.metaState and (KeyEvent.META_CTRL_MASK or KeyEvent.META_ALT_MASK).inv())
        if (base > 0) {
            val text = String(Character.toChars(base))
            val m = modifiers
            if (ctrl || alt || m.ctrl || m.alt) {
                session?.sendKey(KeyCode.Char(text), ctrl || m.ctrl, alt || m.alt, shift)
                if (m != Modifiers.NONE) consumeModifiers()
            } else {
                session?.sendText(text)
            }
            return true
        }
        return super.onKeyDown(keyCode, event)
    }

    fun zoom(steps: Int) {
        fontSizeSp = (fontSizeSp + steps).coerceIn(7f, 28f)
        applyFont()
        sendSize()
        refresh()
    }

    val gridSize: Pair<Int, Int> get() = cols to rows
    val fontSize: Int get() = fontSizeSp.roundToInt()

    companion object {
        private const val OPAQUE = 0xff000000.toInt()
        private const val DEFAULT_BG = 0xff15171c.toInt()
    }
}

/** Ctrl/Alt from the extra-keys row: one key, or held while [locked]. */
data class Modifiers(val ctrl: Boolean, val alt: Boolean, val locked: Boolean) {
    companion object {
        val NONE = Modifiers(ctrl = false, alt = false, locked = false)
    }
}
