package se.vrcu.core.layout;

import java.util.ArrayList;
import java.util.List;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** One host monitor as the host reports it. x and y are Windows virtual desktop pixels. */
public record Monitor(String id, String name, int x, int y, int width, int height,
                      double refreshHz, boolean primary, int sunshinePort) {
    public static List<Monitor> parseLayout(JSONObject message) throws JSONException {
        JSONArray array = message.getJSONArray("monitors");
        List<Monitor> monitors = new ArrayList<>();
        for (int i = 0; i < array.length(); i++) {
            JSONObject m = array.getJSONObject(i);
            int width = m.getInt("width"), height = m.getInt("height");
            if (width <= 0 || height <= 0) throw new JSONException("monitor has no size");
            String id = m.get("id").toString();
            monitors.add(new Monitor(id, m.optString("name", id), m.getInt("x"), m.getInt("y"),
                    width, height, m.optDouble("refresh_hz", 60), m.optBoolean("primary"),
                    m.getInt("sunshine_port")));
        }
        return monitors;
    }
}
