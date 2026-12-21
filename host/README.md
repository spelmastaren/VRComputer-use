# Värdappen

Körs på speldatorn (Windows 11). Den strömmar alla skärmar genom
[Sunshine](https://github.com/LizardByte/Sunshine/releases) och tar emot mus och
tangentbord från VR-appen eller en klientdator. Hur delarna pratar med varandra
står i [docs/protocol.md](../docs/protocol.md).

## Installera

1. Installera Sunshine. Du behöver inte ställa in något i det.
2. Öppna en terminal som administratör i mappen med `vrcu-host.exe` och kör
   `.\vrcu-host.exe install`. Då startar värden med Windows och fungerar även på
   inloggningsskärmen.
3. Starta `C:\Program Files\VRComputerUse\vrcu-host-ui.exe` och välj
   **Parkoppla en ny enhet**.

`.\vrcu-host.exe uninstall` tar bort tjänsten men behåller parkopplingarna.

Brandväggen öppnas bara för nätverk som Windows räknar som privata.

## Utveckla

- `cargo run -p vrcu-host -- run --mock` låtsas ha två skärmar och skriver ut den
  indata som kommer in. Det fungerar på Linux och kräver inte Sunshine.
- `cargo run -p vrcu-host -- pair` visar en PIN-kod.
- `cargo test -p vrcu-host` kör testerna.
- `cargo build -p vrcu-host --release --target x86_64-pc-windows-gnu` bygger för
  Windows från Linux och kräver `mingw-w64`.

## Så fungerar det

- Sunshine strömmar en skärm i taget. Därför startar värden ett Sunshine per
  skärm, med egen port från 48100 och uppåt, så att ett annat Sunshine kan köras
  samtidigt.
- Sunshine berättar bara i sin logg vad det kallar skärmarna. En ny skärm gör
  därför att värden först startar Sunshine en kort stund för att läsa loggen.
- Tjänsten startar värden med systemrättigheter i den session som syns på
  skärmen. Utan det går det inte att se eller styra inloggningsskärmen.

## Begränsningar

- Spel med strängt fuskskydd kan ignorera mus och tangentbord som skickas av ett
  program.
- Vid parkopplingen litar enheten på den dator som svarar. Parkoppla därför på
  ett nätverk du litar på.
