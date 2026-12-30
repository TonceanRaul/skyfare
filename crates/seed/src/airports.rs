//! A fixed list of real airports (approximate coordinates). The first 16 are used as hubs.
pub struct Airport {
    pub iata: &'static str,
    pub name: &'static str,
    pub city: &'static str,
    pub country: &'static str,
    pub lat: f64,
    pub lon: f64,
    pub tz: &'static str,
}

macro_rules! ap {
    ($i:expr, $n:expr, $c:expr, $cc:expr, $lat:expr, $lon:expr, $tz:expr) => {
        Airport { iata: $i, name: $n, city: $c, country: $cc, lat: $lat, lon: $lon, tz: $tz }
    };
}

pub const HUBS: usize = 16;

pub const AIRPORTS: &[Airport] = &[
    // hubs
    ap!("LHR", "Heathrow", "London", "GB", 51.470, -0.454, "Europe/London"),
    ap!("CDG", "Charles de Gaulle", "Paris", "FR", 49.010, 2.548, "Europe/Paris"),
    ap!("FRA", "Frankfurt am Main", "Frankfurt", "DE", 50.034, 8.562, "Europe/Berlin"),
    ap!("AMS", "Schiphol", "Amsterdam", "NL", 52.310, 4.768, "Europe/Amsterdam"),
    ap!("IST", "Istanbul Airport", "Istanbul", "TR", 41.275, 28.752, "Europe/Istanbul"),
    ap!("MAD", "Adolfo Suarez Madrid-Barajas", "Madrid", "ES", 40.472, -3.561, "Europe/Madrid"),
    ap!("MUC", "Munich", "Munich", "DE", 48.354, 11.786, "Europe/Berlin"),
    ap!("DXB", "Dubai International", "Dubai", "AE", 25.253, 55.364, "Asia/Dubai"),
    ap!("JFK", "John F. Kennedy", "New York", "US", 40.641, -73.778, "America/New_York"),
    ap!("ATL", "Hartsfield-Jackson", "Atlanta", "US", 33.640, -84.427, "America/New_York"),
    ap!("ORD", "O'Hare", "Chicago", "US", 41.974, -87.907, "America/Chicago"),
    ap!("LAX", "Los Angeles International", "Los Angeles", "US", 33.942, -118.408, "America/Los_Angeles"),
    ap!("SIN", "Changi", "Singapore", "SG", 1.364, 103.991, "Asia/Singapore"),
    ap!("HND", "Haneda", "Tokyo", "JP", 35.549, 139.780, "Asia/Tokyo"),
    ap!("DOH", "Hamad International", "Doha", "QA", 25.273, 51.608, "Asia/Qatar"),
    ap!("FCO", "Fiumicino", "Rome", "IT", 41.800, 12.239, "Europe/Rome"),
    // others
    ap!("OTP", "Henri Coanda", "Bucharest", "RO", 44.571, 26.085, "Europe/Bucharest"),
    ap!("CLJ", "Avram Iancu", "Cluj-Napoca", "RO", 46.785, 23.686, "Europe/Bucharest"),
    ap!("TSR", "Traian Vuia", "Timisoara", "RO", 45.810, 21.338, "Europe/Bucharest"),
    ap!("IAS", "Iasi", "Iasi", "RO", 47.178, 27.621, "Europe/Bucharest"),
    ap!("BUD", "Ferenc Liszt", "Budapest", "HU", 47.439, 19.262, "Europe/Budapest"),
    ap!("VIE", "Vienna International", "Vienna", "AT", 48.110, 16.570, "Europe/Vienna"),
    ap!("PRG", "Vaclav Havel", "Prague", "CZ", 50.101, 14.260, "Europe/Prague"),
    ap!("WAW", "Chopin", "Warsaw", "PL", 52.166, 20.967, "Europe/Warsaw"),
    ap!("KRK", "John Paul II", "Krakow", "PL", 50.078, 19.785, "Europe/Warsaw"),
    ap!("BER", "Brandenburg", "Berlin", "DE", 52.366, 13.503, "Europe/Berlin"),
    ap!("HAM", "Hamburg", "Hamburg", "DE", 53.630, 9.988, "Europe/Berlin"),
    ap!("ZRH", "Zurich", "Zurich", "CH", 47.458, 8.555, "Europe/Zurich"),
    ap!("GVA", "Geneva", "Geneva", "CH", 46.238, 6.109, "Europe/Zurich"),
    ap!("BRU", "Brussels", "Brussels", "BE", 50.901, 4.484, "Europe/Brussels"),
    ap!("CPH", "Copenhagen", "Copenhagen", "DK", 55.618, 12.656, "Europe/Copenhagen"),
    ap!("ARN", "Arlanda", "Stockholm", "SE", 59.650, 17.919, "Europe/Stockholm"),
    ap!("OSL", "Gardermoen", "Oslo", "NO", 60.194, 11.100, "Europe/Oslo"),
    ap!("HEL", "Helsinki-Vantaa", "Helsinki", "FI", 60.317, 24.963, "Europe/Helsinki"),
    ap!("DUB", "Dublin", "Dublin", "IE", 53.421, -6.270, "Europe/Dublin"),
    ap!("MAN", "Manchester", "Manchester", "GB", 53.354, -2.275, "Europe/London"),
    ap!("EDI", "Edinburgh", "Edinburgh", "GB", 55.950, -3.373, "Europe/London"),
    ap!("LIS", "Humberto Delgado", "Lisbon", "PT", 38.774, -9.134, "Europe/Lisbon"),
    ap!("OPO", "Francisco Sa Carneiro", "Porto", "PT", 41.248, -8.681, "Europe/Lisbon"),
    ap!("BCN", "El Prat", "Barcelona", "ES", 41.297, 2.078, "Europe/Madrid"),
    ap!("AGP", "Malaga-Costa del Sol", "Malaga", "ES", 36.675, -4.499, "Europe/Madrid"),
    ap!("PMI", "Palma de Mallorca", "Palma", "ES", 39.552, 2.739, "Europe/Madrid"),
    ap!("NCE", "Cote d'Azur", "Nice", "FR", 43.658, 7.216, "Europe/Paris"),
    ap!("LYS", "Saint-Exupery", "Lyon", "FR", 45.726, 5.091, "Europe/Paris"),
    ap!("MXP", "Malpensa", "Milan", "IT", 45.630, 8.723, "Europe/Rome"),
    ap!("VCE", "Marco Polo", "Venice", "IT", 45.505, 12.352, "Europe/Rome"),
    ap!("NAP", "Capodichino", "Naples", "IT", 40.886, 14.291, "Europe/Rome"),
    ap!("ATH", "Eleftherios Venizelos", "Athens", "GR", 37.936, 23.947, "Europe/Athens"),
    ap!("SOF", "Sofia", "Sofia", "BG", 42.695, 23.406, "Europe/Sofia"),
    ap!("BEG", "Nikola Tesla", "Belgrade", "RS", 44.818, 20.309, "Europe/Belgrade"),
    ap!("ZAG", "Franjo Tudman", "Zagreb", "HR", 45.743, 16.069, "Europe/Zagreb"),
    ap!("SAW", "Sabiha Gokcen", "Istanbul", "TR", 40.898, 29.309, "Europe/Istanbul"),
    ap!("TLV", "Ben Gurion", "Tel Aviv", "IL", 32.011, 34.887, "Asia/Jerusalem"),
    ap!("CAI", "Cairo International", "Cairo", "EG", 30.112, 31.400, "Africa/Cairo"),
    ap!("BOS", "Logan", "Boston", "US", 42.366, -71.010, "America/New_York"),
    ap!("IAD", "Dulles", "Washington", "US", 38.953, -77.456, "America/New_York"),
    ap!("MIA", "Miami International", "Miami", "US", 25.793, -80.290, "America/New_York"),
    ap!("DFW", "Dallas/Fort Worth", "Dallas", "US", 32.900, -97.040, "America/Chicago"),
    ap!("DEN", "Denver International", "Denver", "US", 39.856, -104.674, "America/Denver"),
    ap!("SFO", "San Francisco International", "San Francisco", "US", 37.622, -122.379, "America/Los_Angeles"),
    ap!("SEA", "Seattle-Tacoma", "Seattle", "US", 47.450, -122.309, "America/Los_Angeles"),
    ap!("YYZ", "Pearson", "Toronto", "CA", 43.678, -79.625, "America/Toronto"),
    ap!("YUL", "Trudeau", "Montreal", "CA", 45.470, -73.741, "America/Toronto"),
    ap!("MEX", "Benito Juarez", "Mexico City", "MX", 19.436, -99.072, "America/Mexico_City"),
    ap!("GRU", "Guarulhos", "Sao Paulo", "BR", -23.432, -46.469, "America/Sao_Paulo"),
    ap!("EZE", "Ministro Pistarini", "Buenos Aires", "AR", -34.822, -58.536, "America/Argentina/Buenos_Aires"),
    ap!("JNB", "O. R. Tambo", "Johannesburg", "ZA", -26.139, 28.246, "Africa/Johannesburg"),
    ap!("BOM", "Chhatrapati Shivaji Maharaj", "Mumbai", "IN", 19.090, 72.866, "Asia/Kolkata"),
    ap!("DEL", "Indira Gandhi", "Delhi", "IN", 28.556, 77.100, "Asia/Kolkata"),
    ap!("BKK", "Suvarnabhumi", "Bangkok", "TH", 13.690, 100.750, "Asia/Bangkok"),
    ap!("HKG", "Hong Kong International", "Hong Kong", "HK", 22.308, 113.918, "Asia/Hong_Kong"),
    ap!("ICN", "Incheon", "Seoul", "KR", 37.460, 126.440, "Asia/Seoul"),
    ap!("SYD", "Kingsford Smith", "Sydney", "AU", -33.946, 151.177, "Australia/Sydney"),
];

/// Great-circle distance in km.
pub fn distance_km(a: &Airport, b: &Airport) -> f64 {
    let (la1, lo1, la2, lo2) = (a.lat.to_radians(), a.lon.to_radians(), b.lat.to_radians(), b.lon.to_radians());
    let h = ((la2 - la1) / 2.0).sin().powi(2) + la1.cos() * la2.cos() * ((lo2 - lo1) / 2.0).sin().powi(2);
    2.0 * 6371.0 * h.sqrt().asin()
}
