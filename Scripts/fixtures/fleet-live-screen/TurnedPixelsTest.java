package dev.tether.agent;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.IntBuffer;
import java.util.Arrays;

/** The emulator supplies an RGBA image with a stride that can differ from the encoder's. */
public final class TurnedPixelsTest {
    public static void main(String[] args) {
        rotation(1, 4, 1, -1, 5, 2, -1, 6, 3);
        rotation(2, 6, 5, -1, 4, 3, -1, 2, 1);
        rotation(3, 3, 6, -1, 2, 5, -1, 1, 4);
        changes();
    }

    private static void rotation(int turns, int... expected) {
        TurnedPixels frame = new TurnedPixels(2, 3, turns);
        int[] source = turns == 2 ? new int[]{1, 2, 9, 3, 4, 9, 5, 6} : new int[]{1, 2, 3, 9, 4, 5, 6};
        int stride = turns == 2 ? 3 : 4;
        if (!frame.read(IntBuffer.wrap(source), stride)) throw new AssertionError("missing first picture");
        int[] output = new int[expected.length];
        Arrays.fill(output, -1);
        frame.write(IntBuffer.wrap(output), 3);
        if (!Arrays.equals(output, expected)) throw new AssertionError("rotation " + turns);
        frame.queued();
        source[stride - 1]++;
        if (frame.read(IntBuffer.wrap(source), stride)) throw new AssertionError("padding counted as a change");
        if (frame.read(IntBuffer.wrap(new int[]{1, 2, 3, 4, 5, 6}), stride - 1)) {
            throw new AssertionError("a different stride counted as a change");
        }
    }

    private static void changes() {
        TurnedPixels frame = new TurnedPixels(3, 2, 1);
        IntBuffer source = ByteBuffer.allocateDirect(6 * 4).order(ByteOrder.nativeOrder()).asIntBuffer();
        if (!frame.read(source, 2)) throw new AssertionError("missing all-zero picture");
        frame.queued();
        if (frame.read(source, 2)) throw new AssertionError("repeated all-zero picture");

        source.put(5, 0x80000000);
        if (!frame.read(source, 2)) throw new AssertionError("missed the last pixel's high bit");
        IntBuffer target = IntBuffer.allocate(6);
        frame.write(target, 3);
        // Delivery failed after the write. The same pixels must still reach the encoder.
        if (!frame.read(source, 2)) throw new AssertionError("remembered an undelivered picture");
        frame.write(target, 3);
        if (target.get(3) != 0x80000000) throw new AssertionError("wrong pixel after failed delivery");
        frame.queued();
        if (frame.read(source, 2)) throw new AssertionError("repeated a delivered picture");

        source.put(5, 0);
        if (!frame.read(source, 2)) throw new AssertionError("missed the return to the original picture");
        frame.write(target, 3);
        if (target.get(3) != 0) throw new AssertionError("stale pixel");
        frame.queued();

        source.put(0, 1);
        source.put(4, 2);
        if (!frame.read(source, 2)) throw new AssertionError("missed a change in the first row");
        frame.write(target, 3);
        if (target.get(2) != 1 || target.get(0) != 2) throw new AssertionError("missed a later row");
    }
}
