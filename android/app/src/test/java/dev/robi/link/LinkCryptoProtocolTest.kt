package dev.robi.link

import dev.robi.link.crypto.LinkCrypto
import dev.robi.link.net.AckPayload
import dev.robi.link.net.LinkException
import dev.robi.link.net.LinkFrame
import dev.robi.link.net.LinkProtocol
import dev.robi.link.net.PairingUri
import dev.robi.link.net.RxChannel
import dev.robi.link.net.TxChannel
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream

class LinkCryptoProtocolTest {
    private fun hexToBytes(hex: String): ByteArray {
        val out = ByteArray(hex.length / 2)
        for (i in out.indices) {
            out[i] = hex.substring(i * 2, i * 2 + 2).toInt(16).toByte()
        }
        return out
    }

    private fun bytesToHex(bytes: ByteArray): String =
        bytes.joinToString("") { "%02x".format(it) }

    @Test
    fun hkdfMatchesRfc5869Vector1() {
        val ikm = ByteArray(22) { 0x0b }
        val salt = hexToBytes("000102030405060708090a0b0c")
        val info = hexToBytes("f0f1f2f3f4f5f6f7f8f9")
        val expectedPrk = hexToBytes("077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5")
        val expectedOkm = hexToBytes(
            "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865",
        )

        val prk = LinkCrypto.hkdfExtract(salt, ikm)
        assertArrayEquals(expectedPrk, prk)
        assertArrayEquals(expectedOkm, LinkCrypto.hkdfExpand(prk, info, 42))
        assertArrayEquals(expectedOkm.copyOfRange(0, 32), LinkCrypto.hkdfSha256(salt, ikm, info))
    }

    @Test
    fun matchesRustExactWireVectorByteForByte() {
        val psk = ByteArray(32) { 0x42 }
        val cNonce = ByteArray(32) { 0x11 }
        val expectedHelloC = "52424c3101001111111111111111111111111111111111111111111111111111111111111111b26d7b0224148333227de304160f9df96abb7127e656153305759cce8cc2bcf3"
        val serverHelloHex = "52424c310100222222222222222222222222222222222222222222222222222222222222222246c054876f63ac8158f448dbe2c72217b1a26d02de7e04eec95958edcefc490a"
        val expectedC2s = "9aef6c5ac5b898348e77b10eec1e5e2b13bd64fb53ae176ba96bc20d5593efa4"
        val expectedS2c = "4bb0ba50b2c74d4db3bc5ba302db68553d8dae00adbf42b260c3615e144206f8"
        val expectedFrame = "524c010100000000000000000000000ef10cefcaa39a3bcea3bdb512d45893977a09d3a43921be4740e5c907c481"

        val helloC = LinkProtocol.buildClientHello(psk, cNonce)
        assertEquals(expectedHelloC, bytesToHex(helloC))

        val keys = LinkProtocol.verifyServerHello(psk, cNonce, hexToBytes(serverHelloHex))
        assertEquals(expectedC2s, bytesToHex(keys.keyC2s))
        assertEquals(expectedS2c, bytesToHex(keys.keyS2c))

        val out = ByteArrayOutputStream()
        val tx = TxChannel(out, keys.keyC2s, LinkProtocol.DIR_C2S)
        assertEquals(0L, tx.writeFrame(LinkFrame.ClipText("halo robi link")))
        assertEquals(expectedFrame, bytesToHex(out.toByteArray()))

        val rx = RxChannel(ByteArrayInputStream(out.toByteArray()), keys.keyC2s, LinkProtocol.DIR_C2S)
        val (seq, frame) = rx.readFrame()
        assertEquals(0L, seq)
        assertEquals(LinkFrame.ClipText("halo robi link"), frame)
    }

    @Test(expected = LinkException::class)
    fun rejectsAadTamper() {
        val key = ByteArray(32) { 0x55 }
        val out = ByteArrayOutputStream()
        TxChannel(out, key, LinkProtocol.DIR_C2S).writeFrame(LinkFrame.ClipText("secret"))
        val tampered = out.toByteArray()
        tampered[tampered.lastIndex] = (tampered.last().toInt() xor 0x01).toByte()
        RxChannel(ByteArrayInputStream(tampered), key, LinkProtocol.DIR_C2S).readFrame()
    }

    @Test(expected = LinkException::class)
    fun rejectsReplaySeq() {
        val key = ByteArray(32) { 0x77 }
        val out = ByteArrayOutputStream()
        TxChannel(out, key, LinkProtocol.DIR_C2S).writeFrame(LinkFrame.Ping)
        val f0 = out.toByteArray()
        val replayed = f0 + f0
        val rx = RxChannel(ByteArrayInputStream(replayed), key, LinkProtocol.DIR_C2S)
        assertEquals(0L to LinkFrame.Ping, rx.readFrame())
        rx.readFrame()
    }

    @Test(expected = LinkException::class)
    fun rejectsOversizedPayloadLenBeforeAlloc() {
        val hdr = byteArrayOf(
            'R'.code.toByte(), 'L'.code.toByte(), 0x01, 0x01,
            0, 0, 0, 0, 0, 0, 0, 0,
            0xFF.toByte(), 0xFF.toByte(), 0xFF.toByte(), 0xFF.toByte(),
        )
        LinkProtocol.parseFrameHeader(hdr)
    }

    @Test(expected = LinkException::class)
    fun enforcesMaxSessionFramesLimit() {
        val tx = TxChannel(ByteArrayOutputStream(), ByteArray(32) { 0x33 }, LinkProtocol.DIR_S2C, LinkProtocol.MAX_SESSION_FRAMES)
        tx.writeFrame(LinkFrame.Ping)
    }

    @Test
    fun ackRoundTripWorks() {
        val key = ByteArray(32) { 0x12 }
        val out = ByteArrayOutputStream()
        TxChannel(out, key, LinkProtocol.DIR_C2S).writeFrame(LinkFrame.Ack(AckPayload(7L, 99L, LinkProtocol.ACK_OK)))
        val rx = RxChannel(ByteArrayInputStream(out.toByteArray()), key, LinkProtocol.DIR_C2S)
        assertEquals(0L to LinkFrame.Ack(AckPayload(7L, 99L, LinkProtocol.ACK_OK)), rx.readFrame())
    }

    @Test
    fun rfc1918ValidatorAcceptsPrivateAndRejectsPublicOrLoopback() {
        for (ip in listOf("10.0.0.1", "172.16.5.4", "172.31.255.254", "192.168.1.2")) {
            assertTrue("expected private: $ip", PairingUri.isRfc1918Ipv4(ip))
        }
        for (ip in listOf("8.8.8.8", "172.15.0.1", "172.32.0.1", "169.254.1.1", "127.0.0.1", "999.1.1.1", "")) {
            assertFalse("expected rejected: $ip", PairingUri.isRfc1918Ipv4(ip))
        }
    }

    @Test
    fun pairingUriParserValidatesSchemePrivateIpPortAndExact32BytePsk() {
        val psk = ByteArray(32) { 0xAB.toByte() }
        val pskB64 = java.util.Base64.getUrlEncoder().withoutPadding().encodeToString(psk)
        val fp = bytesToHex(LinkCrypto.sha256(psk).copyOfRange(0, 4))
        val parsed = PairingUri.parse("robilink://v1?ip=192.168.1.10&port=52841&psk=$pskB64&fp=$fp&name=My%20PC")
        assertEquals("192.168.1.10", parsed.ip)
        assertEquals(52841, parsed.port)
        assertArrayEquals(psk, parsed.psk)
        assertEquals(fp, parsed.fingerprint)
        assertEquals("My PC", parsed.pcName)

        for (bad in listOf(
            "https://example.com",
            "robilink://v1?ip=8.8.8.8&port=52841&psk=$pskB64&fp=$fp&name=PC",
            "robilink://v1?ip=192.168.1.10&port=80&psk=$pskB64&fp=$fp&name=PC",
            "robilink://v1?ip=192.168.1.10&port=52841&psk=AAAA&fp=$fp&name=PC",
            "robilink://v1?ip=192.168.1.10&port=52841&psk=$pskB64&fp=00000000&name=PC",
        )) {
            var failed = false
            try {
                PairingUri.parse(bad)
            } catch (_: IllegalArgumentException) {
                failed = true
            }
            assertTrue("expected rejection for $bad", failed)
        }
    }

    @Test
    fun fileMetaAndChunkRoundTripWorks() {
        val key = ByteArray(32) { 0x44 }
        val meta = dev.robi.link.net.FileMetaPayload(
            transferId = 42L,
            filename = "report.pdf",
            sizeBytes = 131_072L,
            sha256Hex = "a".repeat(64),
        )
        val chunkData = ByteArray(1024) { 0x5A }
        val out = ByteArrayOutputStream()
        val tx = TxChannel(out, key, LinkProtocol.DIR_C2S)
        tx.writeFrame(LinkFrame.FileMeta(meta))
        tx.writeFrame(LinkFrame.FileChunk(42L, chunkData))

        val rx = RxChannel(ByteArrayInputStream(out.toByteArray()), key, LinkProtocol.DIR_C2S)
        assertEquals(0L to LinkFrame.FileMeta(meta), rx.readFrame())
        val (seq1, f1) = rx.readFrame()
        assertEquals(1L, seq1)
        assertTrue(f1 is LinkFrame.FileChunk)
        val fc = f1 as LinkFrame.FileChunk
        assertEquals(42L, fc.transferId)
        assertArrayEquals(chunkData, fc.data)
    }

    @Test
    fun fileNameSanitizerRejectsTraversalBidiAndReservedNames() {
        val longName = "a".repeat(126) + ".txt"
        for (bad in listOf(
            "", ".", "..", "../a.txt", "a\\b.txt", "C:x.txt",
            "CON", "nul.txt", "com1.log", "LPT9",
            "evil\u202Egpj.exe", "bad\u2066.txt", "dot.", "space ", longName,
        )) {
            var rejected = false
            try {
                dev.robi.link.net.FileNameSanitizer.sanitize(bad)
            } catch (_: IllegalArgumentException) {
                rejected = true
            }
            assertTrue("expected rejection for $bad", rejected)
        }
        assertEquals("laporan-2027.pdf", dev.robi.link.net.FileNameSanitizer.sanitize("laporan-2027.pdf"))
    }
}
