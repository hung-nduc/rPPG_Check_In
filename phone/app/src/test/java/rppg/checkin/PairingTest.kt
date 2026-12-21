package rppg.checkin

import com.google.zxing.BarcodeFormat
import com.google.zxing.EncodeHintType
import com.google.zxing.qrcode.QRCodeWriter
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.io.ByteArrayInputStream
import java.util.Base64
import java.security.cert.CertificateException
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate

class PairingTest {
    // Two throw-away self-signed P-256 certificates (keytool); the literals are SHA-256 of their DER.
    private val fpA = "ae6d9c75e78d1ea31191ca295ddea18fe3b0353d68547ce542db7706cfddc947"
    private val fpB = "f165659dd9828215304db6d92b5b598d5cad419c639a2b3289cc17c8581cb04e"

    private val pemA = """
-----BEGIN CERTIFICATE-----
MIIBODCB3qADAgECAgkA70W8i+heua4wCgYIKoZIzj0EAwMwEDEOMAwGA1UEAxMF
aHViLWEwHhcNMjYxMjIwMTIyMTIwWhcNMzYxMjE3MTIyMTIwWjAQMQ4wDAYDVQQD
EwVodWItYTBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABM7k18VlcnTu16TH50lR
pKrkKJgNk57v16S5jBVL45YHcKxnI+5ht3pE1A2IxZVIyMmxl/EL6hIHw77tmQ+I
W8ejITAfMB0GA1UdDgQWBBRQiwkuM2J0wx7xoWWtgOnDGxjjFzAKBggqhkjOPQQD
AwNJADBGAiEArxfEtHEXx/L1YaBHI8m9uA7YRNgxhMD8BA8F7mK2tC0CIQDNvInC
R4qBix2rEQerxQJMmSWF6whKtee25TokWqzxcA==
-----END CERTIFICATE-----
    """.trimIndent()

    private val pemB = """
-----BEGIN CERTIFICATE-----
MIIBNzCB3aADAgECAggMXeJhfZd4KzAKBggqhkjOPQQDAzAQMQ4wDAYDVQQDEwVo
dWItYjAeFw0yNjEyMjAxMjIxMjJaFw0zNjEyMTcxMjIxMjJaMBAxDjAMBgNVBAMT
BWh1Yi1iMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEJSfgBiUsJ4JPT6sUi33a
A8eh4ZAfL/CPrq7KSZlPc65ypfIG405EIcRvCj5hlXgezwDUokAh7vYgDu56GGN2
PaMhMB8wHQYDVR0OBBYEFAZzbX1XV0Fdhq7HcO7odxepqW4AMAoGCCqGSM49BAMD
A0kAMEYCIQCcBQGcVWI+wwHZpWnE7kfNDTPb5SLUxBHxTzMkCosWZAIhAImymwOS
pSNLENZDZB7NicSsl9tb/7lSbVqS//7+E/1R
-----END CERTIFICATE-----
    """.trimIndent()

    private fun cert(pem: String) =
        CertificateFactory.getInstance("X.509").generateCertificate(ByteArrayInputStream(pem.toByteArray())) as X509Certificate

    private fun qr(
        v: String = "1",
        h: String = "192.168.88.10",
        p: String = "8443",
        id: String = fpA.take(8),
        fp: String = fpA,
        c: String = "483920",
        n: String = "plutoniumhost",
    ) = "rppg://pair?v=$v&h=$h&p=$p&id=$id&fp=$fp&c=$c&n=$n"

    // ---- QR text ----

    @Test
    fun parsesAValidCode() {
        val q = QrParser.parse(qr(n = "my%20hub"))!!
        assertEquals(QrPayload("192.168.88.10", 8443, fpA.take(8), fpA, "483920", "my hub"), q)
    }

    @Test
    fun acceptsHostNamesAndMissingName() {
        assertEquals("hub.local", QrParser.parse(qr(h = "hub.local"))?.host)
        assertEquals("", QrParser.parse("rppg://pair?v=1&h=10.0.0.2&p=1&id=${fpA.take(8)}&fp=$fpA&c=000001")?.name)
        assertEquals(65535, QrParser.parse(qr(p = "65535"))?.port)
    }

    @Test
    fun rejectsEachInvalidField() {
        val bad = listOf(
            null, "", "https://pair?v=1", "rppg://pair", qr(v = "2"), qr(v = ""),
            qr(h = "300.1.1.1"), qr(h = "a b"), qr(h = "http://x"), qr(h = ""),
            qr(p = "0"), qr(p = "65536"), qr(p = "-1"), qr(p = "80a"), qr(p = ""),
            qr(fp = fpA.uppercase()), qr(fp = fpA.take(63)), qr(fp = fpA + "0"), qr(fp = "g" + fpA.drop(1)),
            qr(id = "12345678"), qr(id = fpA.take(7)),
            qr(c = "12345"), qr(c = "1234567"), qr(c = "12345a"), qr(c = ""),
            qr() + "&c=111111", // repeated key
            "rppg://pair?v=1&h=1.2.3.4&p=8443&id=${fpA.take(8)}&fp=$fpA", // no code
            "rppg://pair?v=1&h=1.2.3.4&p=8443&id=${fpA.take(8)}&fp=$fpA&c=483920&junk",
            "rppg://pair?" + "v=1&".repeat(300),
        )
        for (b in bad) assertNull("should be rejected: $b", QrParser.parse(b))
    }

    @Test
    fun qrImageRoundTrip() {
        val text = qr()
        val m = QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, 300, 300, mapOf(EncodeHintType.MARGIN to 2))
        val px = IntArray(300 * 300) { i -> if (m.get(i % 300, i / 300)) 0xFF000000.toInt() else 0xFFFFFFFF.toInt() }
        assertEquals(text, QrDecoder.decode(px, 300, 300))
        assertNotNull(QrParser.parse(QrDecoder.decode(px, 300, 300)))
        assertNull(QrDecoder.decode(IntArray(100 * 100) { 0xFF808080.toInt() }, 100, 100))
    }

    // ---- Fingerprints ----

    @Test
    fun fingerprintOfTheTestCertificates() {
        assertEquals(fpA, Fingerprint.of(cert(pemA)))
        assertEquals(fpB, Fingerprint.of(cert(pemB)))
    }

    @Test
    fun shortFormAndHexAndCompare() {
        assertEquals("ae6d 9c75", Fingerprint.short(fpA))
        assertEquals("00ff7f", Fingerprint.hex(byteArrayOf(0, -1, 127)))
        assertTrue(Fingerprint.matches(fpA, fpA))
        assertTrue(Fingerprint.matches(fpA, fpA.uppercase()))
        assertFalse(Fingerprint.matches(fpA, fpB))
        assertFalse(Fingerprint.matches(fpA, fpA.take(63)))
        assertTrue(Fingerprint.isValid(fpA))
        assertFalse(Fingerprint.isValid(fpA.uppercase()))
    }

    // ---- Pinned trust ----

    @Test
    fun pinAcceptsOnlyTheMatchingLeaf() {
        val tm = PinnedTls(fpA).trustManager
        tm.checkServerTrusted(arrayOf(cert(pemA)), "ECDHE_ECDSA")
        try {
            tm.checkServerTrusted(arrayOf(cert(pemB)), "ECDHE_ECDSA")
            fail("a different certificate must be rejected")
        } catch (e: CertificateException) {
            assertTrue(isPinMismatch(e))
        }
        try {
            tm.checkServerTrusted(emptyArray(), "x")
            fail("no certificate must be rejected")
        } catch (e: CertificateException) {
            assertTrue(isPinMismatch(e))
        }
    }

    @Test
    fun pinChecksTheLeafNotTheRestOfTheChain() {
        val tm = PinnedTls(fpA).trustManager
        tm.checkServerTrusted(arrayOf(cert(pemA), cert(pemB)), "x")
        try {
            tm.checkServerTrusted(arrayOf(cert(pemB), cert(pemA)), "x")
            fail("the leaf decides")
        } catch (e: CertificateException) {
            // expected
        }
    }

    @Test
    fun pinMismatchIsFoundInWrappedCauses() {
        val wrapped = javax.net.ssl.SSLHandshakeException("x").apply { initCause(PinMismatchException("m")) }
        assertTrue(isPinMismatch(java.io.IOException("outer", wrapped)))
        assertFalse(isPinMismatch(java.io.IOException("plain")))
        assertFalse(isPinMismatch(null))
    }

    @Test
    fun socketFactoryExists() {
        assertNotNull(PinnedTls(fpA).socketFactory)
    }

    // ---- Stored pairing and the hub's answer ----

    private val answer = """{"device_id":"d7","token":"tok","hub_id":"${fpA.take(8)}","hub_name":"plutoniumhost","fp":"$fpA",
        "mqtt":{"port":8883,"tls":true,"user":"phone","password":"s3cret"}}"""

    @Test
    fun answerBecomesAPairingAndSurvivesStorage() {
        val p = HubPairing.fromAnswer(answer, "192.168.88.10", 8443, fpA)!!
        assertEquals(HubPairing("192.168.88.10", 8443, fpA.take(8), "plutoniumhost", fpA, "tok", "d7", 8883, "phone", "s3cret"), p)
        assertEquals(p, HubPairing.fromJson(p.toJson()))
        assertEquals("ae6d 9c75", p.shortFingerprint)
    }

    @Test
    fun pairAnswerCarriesTheTechnicianPin() {
        val hash = Base64.getEncoder().encodeToString(TechPin.derive("482915", ByteArray(16) { 3 }, 1_000, 32))
        val salt = Base64.getEncoder().encodeToString(ByteArray(16) { 3 })
        val withPin = answer.replace("\"mqtt\"", "\"pin\":{\"salt\":\"$salt\",\"iter\":1000,\"hash\":\"$hash\"},\"mqtt\"")
        val pin = TechPin.fromPairAnswer(withPin)!!
        assertTrue(pin.verify("482915"))
        assertFalse(pin.verify("482916"))
        // stored the way the retained topic's record is, and read back the same way
        val stored = TechPin.parse(pin.toJson().toString())!!
        assertTrue(stored.verify("482915"))
        // the pairing itself is unchanged by the extra field
        assertEquals(HubPairing.fromAnswer(answer, "1.2.3.4", 8443, fpA), HubPairing.fromAnswer(withPin, "1.2.3.4", 8443, fpA))
    }

    @Test
    fun pairAnswerWithoutOrWithBadPinGivesNoPin() {
        assertNull(TechPin.fromPairAnswer(answer))
        assertNull(TechPin.fromPairAnswer(answer.replace("\"mqtt\"", "\"pin\":null,\"mqtt\"")))
        assertNull(TechPin.fromPairAnswer(answer.replace("\"mqtt\"", "\"pin\":{\"salt\":\"AA==\",\"iter\":5,\"hash\":\"AA==\"},\"mqtt\"")))
        assertNull(TechPin.fromPairAnswer("not json"))
    }

    @Test
    fun answerWithAnotherFingerprintOrMissingFieldsIsRefused() {
        assertNull(HubPairing.fromAnswer(answer, "1.2.3.4", 8443, fpB))
        assertNull(HubPairing.fromAnswer(answer.replace("\"token\":\"tok\",", ""), "1.2.3.4", 8443, fpA))
        assertNull(HubPairing.fromAnswer("not json", "1.2.3.4", 8443, fpA))
    }

    @Test
    fun damagedStoredPairingIsNull() {
        assertNull(HubPairing.fromJson(null))
        assertNull(HubPairing.fromJson(""))
        assertNull(HubPairing.fromJson("{"))
        assertNull(HubPairing.fromJson("""{"address":"1.2.3.4"}"""))
    }

    // ---- Wire format, errors, hub list ----

    @Test
    fun requestBodyHasTheContractFields() {
        val j = org.json.JSONObject(PairWire.request("483920", PairWire.deviceName("SM-S911U"), "SM-S911U", 34))
        assertEquals("483920", j.getString("code"))
        assertEquals("SM-S911U kiosk", j.getJSONObject("device").getString("name"))
        assertEquals("SM-S911U", j.getJSONObject("device").getString("model"))
        assertEquals(34, j.getJSONObject("device").getInt("android"))
    }

    @Test
    fun errorsAreReadable() {
        assertEquals("Wrong code", PairWire.errorFor(401))
        assertTrue(PairWire.errorFor(429).contains("Too many"))
        assertTrue(PairWire.errorFor(404).contains("closed"))
        assertEquals("The hub answered 500", PairWire.errorFor(500))
    }

    @Test
    fun movedHubAndStatusLine() {
        val p = HubPairing.fromAnswer(answer, "192.168.88.10", 8443, fpA)!!
        val same = FoundHub("plutoniumhost", "192.168.88.10", 8443, fpA.take(8), false)
        val moved = FoundHub("plutoniumhost", "192.168.88.20", 8443, fpA.take(8), false)
        val other = FoundHub("laptop", "192.168.88.30", 8443, "deadbeef", true)
        assertNull(HubList.addressUpdate(p, listOf(same, other)))
        assertEquals("192.168.88.20", HubList.addressUpdate(p, listOf(other, moved)))
        assertNull(HubList.addressUpdate(null, listOf(moved)))
        assertEquals("hubs: plutoniumhost (paired), laptop (pairing open)", HubList.line(listOf(same, other), p))
        assertEquals("hubs: none found", HubList.line(emptyList(), null))
    }
}
