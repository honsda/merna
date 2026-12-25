// A coastline from nothing: a plain, a bay, a noisy ridge, sand along the shore,
// snow on the peaks and a hut on the beach.
//
//   merna script check examples/coast.rhai      what it would do
//   merna script show  examples/coast.rhai      the same as canonical TOML
//   merna script run   examples/coast.rhai      build, save and export (verifies)
//   merna script emit  examples/coast.rhai      translate to a WorldPainter script
//
// Every number is deterministic: the same file always writes the same world.

let s = scene_new(#{
    id: "coast",
    title: "Coast",
    width: 512,
    height: 512,
    hoff: 64,      // map value = world height + hoff
    base: 72,
});

// Rolling ground everywhere, then an uplifted, rougher ridge on the eastern half.
s.noise(#{ rect: [0, 0, 512, 512], amplitude: 12, scale: 180.0, seed: 2024, octaves: 4 });
s.height_add(#{ rect: [256, 0, 512, 512], delta: 12 });
s.noise(#{ rect: [256, 0, 512, 512], amplitude: 10, scale: 90.0, seed: 7, octaves: 3 });

// Carve a bay in the west and fill it to sea level.
s.height_add(#{ rect: [0, 0, 160, 512], delta: -20 });
s.water(#{ rect: [0, 0, 160, 512], level: 60 });

// Sand wherever the ground is at or below the shoreline.
s.filter(#{ below: 62, set_terrain: "sand" });

// Rock above the treeline, snow above that.
s.filter(#{ above: 84, only_on: "grass", set_terrain: "stone" });
s.filter(#{ above: 88, set_terrain: "deep_snow" });

s.log("coast: heights and materials painted");

// Save the maps, then export and check the world block for block.
s.save("out/coast");
s.export_world(#{ out: "out/coast-world", verify: true });
