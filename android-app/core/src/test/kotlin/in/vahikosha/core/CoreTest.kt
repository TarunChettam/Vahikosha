package `in`.vahikosha.core

import java.util.Base64
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

class CoreTest {
    private val fp = "ab".repeat(32)

    @Test fun parsesPairingQrFromTheServer() {
        val qr = PairingQr.parse("""{"v":1,"code":"QW4TQ-PWSM9","cert_sha256":"$fp","hosts":["192.168.1.20","OFFICE"],"port":8471}""")
        assertNotNull(qr)
        assertEquals(listOf("192.168.1.20", "OFFICE"), qr.hosts)
        assertNull(PairingQr.parse("hello"))
        assertNull(PairingQr.parse("""{"v":2,"code":"X","cert_sha256":"$fp"}"""))
        assertNull(PairingQr.parse("""{"v":1,"code":"X","cert_sha256":"short"}"""))
    }

    @Test fun normalisesCodesAndFingerprints() {
        assertEquals("QW4TQ-PWSM9", Messages.displayCode("qw4t q pwsm9"))
        assertEquals(fp, Fingerprint.normalise(Fingerprint.format(fp)))
        assertEquals(16, Fingerprint.format(fp).split(" ").size)
        assertEquals("vahikosha-login-v1:n1", Messages.login("n1"))
    }

    @Test fun softwareSignerMakesUncompressedKeysAndDerSignatures() {
        val s = SoftwareSigner()
        val pk = Base64.getDecoder().decode(s.publicKeyB64())
        assertEquals(65, pk.size)
        assertEquals(4.toByte(), pk[0])
        val sig = s.sign("x".toByteArray())
        assertEquals(0x30.toByte(), sig[0], "DER sequence")
        assertTrue(Regex("^[0-9A-F]{4}-[0-9A-F]{4}$").matches(s.shortId()))
    }

    @Test fun plainHttpOnlyToThisDevice() {
        assertFailsWith<IllegalArgumentException> { LocalApi(Endpoint("http://192.168.1.20:8470", null)) }
        assertFailsWith<IllegalArgumentException> { LocalApi(Endpoint("https://192.168.1.20:8471", null)) }
        LocalApi(Endpoint("http://127.0.0.1:8470", null))
    }
}
