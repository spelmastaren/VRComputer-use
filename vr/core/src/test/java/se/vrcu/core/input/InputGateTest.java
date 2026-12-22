package se.vrcu.core.input;

import static org.junit.jupiter.api.Assertions.*;

import java.util.List;
import org.junit.jupiter.api.Test;
import se.vrcu.core.Recorder;

class InputGateTest {
    private final Recorder host = new Recorder();
    private final InputGate gate = new InputGate(host);

    @Test void nothingPassesUntilOpened() {
        gate.key(0x1E, true);
        gate.moveMouse(5, 5);
        gate.mouseButton("left", true);
        gate.wheel(0, 120);
        assertTrue(host.log.isEmpty());
        assertEquals(0, host.mouseX + host.wheelY);
    }

    @Test void doesNotReleaseWhatTheOtherSideNowHolds() {
        gate.setOpen(true);
        gate.key(0x1E, true);
        gate.setOpen(false);
        gate.setOpen(true);
        gate.key(0x1E, false);
        gate.releaseAll();
        assertEquals(List.of("+1e"), host.log);
    }

    @Test void releasesHeldKeysAndButtonsWhenADeviceDisappears() {
        gate.setOpen(true);
        gate.key(0x1E, true);
        gate.mouseButton("left", true);
        gate.releaseAll();
        assertEquals(List.of("+1e", "+left", "-1e", "-left"), host.log);
    }

    @Test void physicalMouseKeepsFractionsAndMapsButtons() {
        gate.setOpen(true);
        PhysicalMouse mouse = new PhysicalMouse(gate);
        for (int i = 0; i < 10; i++) mouse.move(0.3f, -0.3f);
        assertEquals(3, host.mouseX, 1);
        assertEquals(-3, host.mouseY, 1);
        mouse.scroll(0, -1);
        assertEquals(-120, host.wheelY);
        mouse.setButtons(0b01001);
        mouse.setButtons(0b01000);
        mouse.setButtons(0);
        assertEquals(List.of("+left", "+x1", "-left", "-x1"), host.log);
    }
}
