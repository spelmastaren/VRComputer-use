# Använda datorn från ett annat nätverk

Headsetet och klienten ansluter direkt till datorn, även när de är på ett annat nätverk. En liten
server talar bara om för dem var de finns. När de är anslutna används den inte, och du kan till och
med stänga av den utan att sessionen bryts. Bild, ljud, mus, tangentbord och SteamVR går aldrig
genom den.

## Kom igång

1. Starta servern, se [server/README.md](../server/README.md).
2. Klistra in serverns installationskod i hostprogrammet.
3. Välj **Para ny enhet** i hostprogrammet. Det visar serverns adress och en kod på 10 siffror som
   gäller i två minuter.
4. Skriv adressen och koden i headsetet eller klienten. Det görs en gång per enhet och fungerar
   från vilket nätverk som helst.

## När det inte går att ansluta direkt

De flesta nätverk tillåter en direkt anslutning.
[iroh](https://docs.iroh.computer/concepts/relays), som vi bygger på, uppger att det går i ungefär
9 av 10 fall. Det är deras uppgift, vi har inte mätt det på riktiga nätverk. När det inte går säger
appen varför, i stället för att skicka trafiken genom servern.

| Orsak | Det här hjälper |
|---|---|
| Båda nätverken byter portar oförutsägbart, vanligt i mobilnät och på företag | Slå på **UPnP** i routern hemma. Då öppnar hosten porten själv. |
| Routern hemma saknar UPnP | Skicka **UDP-port 47801** vidare till datorn i routerns inställningar. Ge datorn en fast adress i routern också. |
| Din operatör delar en adress mellan flera kunder (CGNAT) | Be operatören om en publik IP-adress, eller om IPv6. |
| Nätverket du är på blockerar UDP, till exempel på vissa hotell och kontor | Använd ett annat nätverk, till exempel mobilens surfzon. |

## Vad som händer när något ändras

Uppmätt mellan simulerade nätverk på en och samma dator, inte över ett riktigt internet:

| Händelse | Resultat |
|---|---|
| Headsetet får ny adress eller byter wifi | Bilden stannar i 0,5 till 1,5 sekunder, sedan fortsätter samma session |
| Datorn får en ny adress | Ungefär 1 sekund |
| Servern stängs av mitt i | Ingenting märks. Den behövs först när ni ska hitta varandra igen |
| Datorn blir strömlös | Visas som avstängd efter ungefär 20 sekunder |

## Starta datorn på distans

SwitchBot-knappen styrs genom SwitchBots egen molntjänst, så den fungerar varifrån som helst. Det
kräver en [SwitchBot Hub](https://www.switch-bot.com/pages/switchbot-hub) hemma, för en ensam Bot
har bara Bluetooth. Appen erbjuder att trycka bara när servern säger att datorn inte är
där. Kontrollera ändå om någon använder den: datorn kan vara på även om internet hemma ligger nere.

## Alla funktioner mellan nätverk

| Funktion | Väg |
|---|---|
| Alla skärmar, ljud och handkontroller | Sunshine och Moonlight, genom anslutningen |
| Mus, tangentbord och muslåsning | Styrkanalen, genom anslutningen |
| Parning | Koden på 10 siffror, från vilket nätverk som helst |
| Är datorn på? | Datorn håller kontakt med servern |
| Klientens mus och tangentbord i VR | Klienten och headsetet ansluter var för sig till datorn, och kan vara på olika nätverk |
| SteamVR | ALVR, genom anslutningen. Se [steamvr.md](steamvr.md) |
| Starta datorn | SwitchBots molntjänst |
