# Natural Earth boundaries

`countries-50m.json` contains Natural Earth 1:50m Admin 0 country polygon rings, grouped by `ISO_A2_EH` (falling back to `ISO_A2`). Longitude and latitude are rounded to integer hundredths of a degree and consecutive duplicate points are removed. Rings retain their order and closing point. The compact JSON contains 238 country-code groups and 99,498 points.

The source is `geojson/ne_50m_admin_0_countries.geojson` from revision `ca96624a56bd078437bca8184e78163e5039ad19` of the Natural Earth vector repository. The program embeds the processed data and reads it once, with no runtime download. [Source](https://github.com/nvkelso/natural-earth-vector/blob/ca96624a56bd078437bca8184e78163e5039ad19/geojson/ne_50m_admin_0_countries.geojson)

Natural Earth data is public domain. Made with Natural Earth. [Terms of use](https://www.naturalearthdata.com/about/terms-of-use/)
