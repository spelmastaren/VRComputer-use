# VR-appen för Quest

Visar alla värddatorns skärmar i VR, placerade som i Windows. Utan riktig mus och riktigt
tangentbord ligger det en styrplatta och ett svenskt tangentbord på bordet, som styrs med händerna.

## Installera

1. Hämta `vr-app` från den senaste gröna körningen under
   [Actions, VR app](https://github.com/spelmastaren/VRComputer-use/actions/workflows/vr.yml) och
   packa upp `app-debug.apk`.
2. Slå på utvecklarläge för headsetet i Meta Horizon-appen och anslut headsetet med USB.
3. Kör `adb install -r app-debug.apk`, eller dra filen till SideQuest.
4. Appen heter **VR Computer use** och ligger under Okända källor.

Byggena signeras med en testnyckel som GitHub sparar mellan körningarna, men inte för alltid. Säger
`adb` att signaturen inte stämmer måste den gamla versionen avinstalleras först, och då försvinner
inställningarna.

## Använda

Första gången: välj att parkoppla i värdappen och skriv in serverns adress och koden med 10 siffror som
den visar. Datorn och headsetet får vara på olika nätverk, både då och sedan, och byta IP-adress när
som helst. Vill du kunna starta datorn härifrån lägger du också till din SwitchBot.

- **Lägg på bordet** i panelen placerar tangentbordet. Håll båda pekfingrarna stilla på bordet där
  det ska ligga.
- Tumme, pekfinger och långfinger trycker. Ringfinger och lillfinger får vila.
- Shift, Ctrl, Alt och Alt Gr ligger kvar till nästa tangent om du bara trycker till dem.
- Styrplattan: ett finger flyttar, tryck klickar, två fingrar rullar, tryck med två fingrar
  högerklickar, och tryck följt av drag drar. Knapparna längst ner går att hålla inne.
- Kopplar du en riktig mus till headsetet försvinner styrplattan, och ett riktigt tangentbord tar
  bort det virtuella. När en klientdator styr försvinner båda.
- Byter du till en annan app pausas bilderna men anslutningen hålls igång, så att allt är framme när du
  kommer tillbaka.
- **Gå in i SteamVR** i menyn startar SteamVR på datorn och öppnar sedan appen ALVR i headsetet. ALVR
  måste vara installerat på båda. Gå tillbaka hit för att få skärmarna igen.
- **Starta datorn** syns bara när datorn verkar vara av, och trycker en gång efter att du svarat ja.

## Så är den byggd

| Mapp | Innehåll |
|---|---|
| `core/` | All logik i vanlig Java: skärmarnas platser, fingertryck, tangentbord, styrplatta, lägen, kontrollkanalen, startknappen |
| `app/` | Android: OpenXR-loopen, ritningarna, strömmarna och inställningarna |
| `moonlight/` | Moonlights anslutning och avkodare, se `UPSTREAM.md` |

Varje skärm är ett eget lager i headsetets kompositor, och avkodaren skriver direkt i det. Bilden
kopieras alltså inte på vägen. Moonlights C-bibliotek klarar en anslutning per process, så varje
skärm har en egen process. Högst sex skärmar kan visas.

Datorn nås genom anslutningsbiblioteket `shared/link`, som öppnar datorns portar på headsetet självt.
`HostTunnel` kör den enda kopian av det, `LinkService` håller den vid liv, och `LinkRoute` översätter
mellan den och resten av appen. Headsetets nyckel ligger i appens privata mapp. `VrcuLink.java` är en
kopia från `shared/link/android` och ska ändras där.

```
./gradlew -p core test       # logiken, kräver bara Java
./gradlew :app:assembleDebug # hela appen, kräver Android SDK och biblioteket nedan
```

GitHub bygger `libvrcu_link.so` innan appen, se `.github/workflows/vr.yml`. Lokalt, från `shared/link`:

```
cargo ndk -t arm64-v8a -P 29 -o ../../vr/app/src/main/jniLibs build --release --locked --features jni
```
