use super::*;

#[test]
fn simple_mouse_strokes_and_limits() {
    assert_eq!(TEMPLATES.len(), 9507);
    assert!(TEMPLATES.iter().all(|t| t.segments.len() <= MAX_SEGMENTS));
    assert_eq!(recognize(&[vec![(20, 50), (140, 50)]], 1), ['一']);
    assert_eq!(
        recognize(&[vec![(20, 50), (140, 50)], vec![(80, 5), (80, 110)]], 1),
        ['十']
    );
    assert!(!recognize(&[vec![(70, 70)]], 9).is_empty());
    assert!(recognize(&[], 9).is_empty());
    assert!(recognize(&[vec![]], 9).is_empty());
    assert!(recognize(&[[(0, 0), (255, 255)].repeat(100)], 9).is_empty());
    assert!(recognize(&vec![vec![(100, 20)]; MAX_STROKES + 1], 9).is_empty());
}

#[test]
fn rare_characters_from_rough_mouse_paths() {
    let yu = vec![
        vec![(20, 65), (175, 55)],
        vec![(35, 85), (37, 125)],
        vec![(35, 85), (83, 82), (80, 123)],
        vec![(38, 125), (84, 122)],
        vec![(10, 160), (95, 135)],
        vec![(99, 15), (116, 103), (145, 161), (181, 182), (183, 147)],
        vec![(150, 78), (99, 115)],
        vec![(161, 100), (106, 142)],
        vec![(173, 127), (95, 180)],
        vec![(135, 20), (158, 40)],
    ];
    let kui = vec![
        vec![(60, 7), (75, 28)],
        vec![(140, 5), (120, 30)],
        vec![(20, 38), (185, 32)],
        vec![(50, 51), (51, 97)],
        vec![(50, 70), (72, 68)],
        vec![(25, 67), (25, 104)],
        vec![(8, 108), (71, 96)],
        vec![(108, 40), (97, 53)],
        vec![(80, 52), (80, 105)],
        vec![(80, 52), (122, 51), (123, 106)],
        vec![(81, 71), (119, 70)],
        vec![(80, 86), (119, 85)],
        vec![(80, 105), (122, 103)],
        vec![(138, 50), (175, 50), (171, 73)],
        vec![(139, 73), (173, 71)],
        vec![(139, 48), (139, 101), (184, 102), (187, 83)],
        vec![(82, 111), (31, 141)],
        vec![(125, 113), (172, 139)],
        vec![(98, 125), (47, 160)],
        vec![(80, 140), (138, 138), (108, 169), (36, 195)],
        vec![(69, 152), (113, 178), (184, 197)],
    ];
    // Simulate a slow drag. Real mouse events often advance by one pixel,
    // including rounding noise that must not turn diagonals into many corners.
    let dense = |strokes: &[Stroke]| -> Vec<Stroke> {
        strokes
            .iter()
            .map(|stroke| {
                let mut path = vec![stroke[0]];
                for pair in stroke.windows(2) {
                    let (a, b) = (pair[0], pair[1]);
                    let steps = a.0.abs_diff(b.0).max(a.1.abs_diff(b.1));
                    for i in 1..=steps {
                        let lerp = |x: u8, y: u8| {
                            (x as f32 + (y as f32 - x as f32) * i as f32 / steps as f32).round()
                                as u8
                        };
                        path.push((lerp(a.0, b.0), lerp(a.1, b.1)));
                    }
                }
                path
            })
            .collect()
    };
    let mut variant = kui.clone();
    variant[3..13].rotate_left(4);
    assert!(recognize(&variant, 9).contains(&'夔'));
    for (ch, strokes) in [('彧', yu), ('夔', kui)] {
        let results = recognize(&strokes, 9);
        assert!(results.contains(&ch), "{ch} {results:?}");
        let results = recognize(&dense(&strokes), 9);
        assert!(results.contains(&ch), "dense {ch} {results:?}");
        let mut noisy = dense(&strokes);
        for path in &mut noisy {
            for p in path.iter_mut().step_by(5) {
                p.0 += 1;
                p.1 += 1;
            }
        }
        let results = recognize(&noisy, 9);
        assert_eq!(results.first(), Some(&ch), "noisy {ch} {results:?}");
    }
}
