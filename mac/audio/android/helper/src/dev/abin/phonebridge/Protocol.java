package dev.abin.phonebridge;

import java.io.DataInputStream;
import java.io.EOFException;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import javax.crypto.Cipher;
import javax.crypto.spec.GCMParameterSpec;
import javax.crypto.spec.SecretKeySpec;

/**
 * Frames exchanged with the Mac over one socket:
 * {@code type (1 byte) | length (2 bytes, little-endian) | payload}, each sealed with the
 * session's AES-256-GCM key and preceded by its sealed length (4 bytes, big-endian).
 * Audio is 16 kHz mono 16-bit little-endian PCM in 20 ms frames.
 */
final class Protocol {
    static final int VERSION = 1;
    static final int SAMPLE_RATE = 16000;
    static final int FRAME_MS = 20;
    static final int FRAME_BYTES = SAMPLE_RATE / 1000 * FRAME_MS * 2;
    static final int MAX_PAYLOAD = 0xFFFF;

    /** Phone to Mac: "PhoneBridge VERSION SAMPLE_RATE FRAME_MS". */
    static final int HELLO = 'H';
    /** Phone to Mac: the caller's voice. */
    static final int DOWNLINK = 'D';
    /** Mac to phone: the Mac microphone, played into the call. */
    static final int UPLINK = 'U';
    /** Phone to Mac: something stopped working, as text. */
    static final int ERROR = 'E';
    /** Phone to Mac: progress, as text. */
    static final int STATUS = 'S';
    /** Phone to Mac: "1" when a call's audio is live, "0" when it ends. */
    static final int CALL = 'C';
    /** Mac to phone: select mac, earpiece, or speaker for the active call. */
    static final int ROUTE = 'R';
    /** Mac to phone: stop. */
    static final int QUIT = 'Q';

    private Protocol() {
    }

    static final class Frame {
        final int type;
        final byte[] payload;

        Frame(int type, byte[] payload) {
            this.type = type;
            this.payload = payload;
        }
    }

    /** Thread-safe sending side plus a single-reader receiving side. */
    static final class Channel {
        /** Nonce directions: phone to Mac, Mac to phone. Each side counts frames, so replays fail. */
        private static final byte OUT = 1, IN = 2;
        private final DataInputStream in;
        private final OutputStream out;
        private final byte[] secureKey;
        private long sent, received;

        Channel(InputStream in, OutputStream out, byte[] secureKey) {
            this.in = new DataInputStream(in);
            this.out = out;
            this.secureKey = secureKey;
        }

        synchronized void send(int type, byte[] payload, int length) throws IOException {
            if (length > MAX_PAYLOAD) {
                throw new IllegalArgumentException("payload too long: " + length);
            }
            byte[] plain = new byte[length + 3];
            plain[0] = (byte) type;
            plain[1] = (byte) (length & 0xFF);
            plain[2] = (byte) ((length >> 8) & 0xFF);
            System.arraycopy(payload, 0, plain, 3, length);
            byte[] encrypted = crypt(Cipher.ENCRYPT_MODE, OUT, sent++, plain);
            out.write(ByteBuffer.allocate(4 + encrypted.length).putInt(encrypted.length).put(encrypted).array());
            out.flush();
        }

        void sendText(int type, String text) throws IOException {
            byte[] bytes = text.getBytes(StandardCharsets.UTF_8);
            send(type, bytes, Math.min(bytes.length, MAX_PAYLOAD));
        }

        /** Returns null once the Mac has closed the connection. */
        Frame receive() throws IOException {
            int length;
            try { length = in.readInt(); } catch (EOFException closed) { return null; }
            if (length < 16 + 3 || length > 16 + 3 + MAX_PAYLOAD) throw new IOException("invalid encrypted audio frame length");
            byte[] encrypted = new byte[length]; in.readFully(encrypted);
            byte[] plain = crypt(Cipher.DECRYPT_MODE, IN, received++, encrypted);
            if (plain.length < 3) throw new IOException("truncated encrypted audio frame");
            int payloadLength = (plain[1] & 0xFF) | ((plain[2] & 0xFF) << 8);
            if (plain.length != payloadLength + 3) throw new IOException("invalid decrypted audio frame length");
            return new Frame(plain[0] & 0xFF, java.util.Arrays.copyOfRange(plain, 3, plain.length));
        }

        private byte[] crypt(int mode, byte direction, long counter, byte[] bytes) throws IOException {
            try {
                byte[] nonce = ByteBuffer.allocate(12).put(direction).putLong(4, counter).array();
                Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
                cipher.init(mode, new SecretKeySpec(secureKey, "AES"), new GCMParameterSpec(128, nonce));
                return cipher.doFinal(bytes);
            } catch (Exception error) { throw new IOException("encrypted audio frame rejected", error); }
        }

        void close() throws IOException { in.close(); out.close(); }
    }
}
