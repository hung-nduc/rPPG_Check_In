package rppg.checkin

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.util.Base64

class BuildInfoTest {
    private val card =
        """{"v":1,"role":"phone","arch":"any","version":"0.2.0","commit":"0123456789abcdef0123456789abcdef01234567",""" +
            """"dirty":false,"built_ms":1798110000000,"proto":1,"release":1}"""
    private val sig = Base64.getEncoder().encodeToString(ByteArray(64) { -1 })

    @Test
    fun `the envelope decodes to the same card text and fits the header`() {
        val envelope = BuildInfo(card, sig).envelope("Android 16", "aarch64")
        assertTrue("base64url without padding", envelope.matches(Regex("[A-Za-z0-9_-]+")))
        assertTrue(envelope.length <= 2048)
        val j = JSONObject(String(Base64.getUrlDecoder().decode(envelope)))
        assertEquals(card, j.getString("card"))
        assertEquals(sig, j.getString("sig"))
        assertEquals("Android 16", j.getString("os"))
        assertEquals("aarch64", j.getString("arch"))
    }

    @Test
    fun `the envelope carries the same fields as the shared test vector`() {
        val vector = JSONObject(File(System.getProperty("rppg.repo"), "test-vectors/build-card.json").readText())
        fun decode(header: String) = JSONObject(String(Base64.getUrlDecoder().decode(header)))
        val want = decode(vector.getString("header"))
        val got = decode(
            BuildInfo(vector.getString("card"), vector.getString("sig")).envelope(want.getString("os"), want.getString("arch")),
        )
        for (key in listOf("card", "sig", "os", "arch")) assertEquals(key, want.getString(key), got.getString(key))
    }

    @Test
    fun `the asset is read back, and a bad one gives an unsigned empty card`() {
        val asset = JSONObject().put("card", card).put("sig", sig).toString()
        assertEquals(card, BuildInfo.parse(asset).card)
        assertEquals(sig, BuildInfo.parse(asset).sig)
        assertEquals("", BuildInfo.parse("not json").card)
        assertEquals("", BuildInfo.parse("not json").sig)
    }

    @Test
    fun `ABIs map to the card's processor names`() {
        assertEquals("aarch64", BuildInfo.arch(arrayOf("arm64-v8a", "armeabi-v7a")))
        assertEquals("x86_64", BuildInfo.arch(arrayOf("x86_64", "arm64-v8a")))
        assertEquals("x86_64", BuildInfo.arch(arrayOf("x86", "x86_64")))
        assertEquals("armeabi-v7a", BuildInfo.arch(arrayOf("armeabi-v7a")))
        assertEquals("unknown", BuildInfo.arch(emptyArray()))
    }

    @Test
    fun `the Setup line names version, short commit and an unsigned build`() {
        val signed = BuildInfo(card, sig).line()
        assertTrue(signed, signed.startsWith("Version 0.2.0 · 0123456 · built "))
        assertTrue(signed, !signed.contains("unsigned"))
        assertTrue(BuildInfo(card, "").line().endsWith("· unsigned"))
        assertEquals("Build unknown", BuildInfo("", "").line())
    }
}
