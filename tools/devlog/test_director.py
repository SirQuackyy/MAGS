"""Provider-free coverage of the director, provenance and long edit clock."""
import hashlib,json,tempfile,unittest
from pathlib import Path
from unittest.mock import patch
from PIL import Image
import film

class Director(unittest.TestCase):
    def setUp(self):
        self.doc={'title':'A tune and a save','tasks':[
            dict(title='Lower the piano',summary='The accompaniment fades over two bars.',status='done',workflow='Soundtrack'),
            dict(title='Load inventory saves',detail='Preserve the old slots.',status='running',workflow='Inventory')]}
    def test_clock_does_not_accumulate_rounding_error(self):
        for length,(target,cap) in film.PRESETS.items():
            p=film.director(dict(self.doc,length=length))
            self.assertLessEqual(sum(len(b['voice'])+2 for b in p['beats']),cap)
            self.assertEqual([c['workflow'] for c in p['chapters']],['Soundtrack','Inventory'])
            self.assertEqual(p['done'],1)
            self.assertIn('two bars',str(p['beats']))
            self.assertNotIn('One seat',str(p['beats']))
            self.assertTrue(len(p['beats'])>=8)
            voice=film.delivery(p)
            def spoken(group,folder,key,selected):
                self.assertEqual(selected,voice)
                n=len(group['beats'])
                return b'x'*(48000*n),list(range(n+1)),film.SOURCE
            with tempfile.TemporaryDirectory() as tmp, patch.object(film,'eleven',side_effect=spoken), patch.object(film,'run'):
                pcm,cuts,source=film.timed_audio(p,Path(tmp)/'work','narrate','test',voice)
            self.assertEqual(len(pcm),target*48000)
            self.assertEqual(cuts[-1],target)
            self.assertTrue(all(b>a for a,b in zip(cuts,cuts[1:])))
            self.assertEqual(source,'ElevenLabs v4')
    def test_every_style_and_generator_has_a_frame(self):
        tested=set()
        for style in film.STYLES:
            p=film.director(dict(self.doc,length='deep',style=style))
            for i,b in enumerate(p['beats']):
                if b['kind'] not in tested:
                    self.assertEqual(film.frame(p,i,1,4,[]).size,(1280,720))
                    tested.add(b['kind'])
        self.assertTrue({'palette','packets','wave','stack','motion','orbit','exploded','flipbook','prop','graph'}<=tested)
    def test_reel_is_content_addressed_and_bound_to_a_chapter(self):
        with tempfile.TemporaryDirectory() as td:
            path=Path(td).resolve()
            def picture(color):
                name=path/'in.png';Image.new('RGB',(128,128),color).save(name)
                h=hashlib.sha256(name.read_bytes()).hexdigest()
                name.rename(path/(h+'.jpg'));return h
            blue=picture('blue');red=picture('red')
            clips=[dict(kind='camera',task=0,title='Empty scene',frames=[blue]),
                   dict(kind='material',task=1,title='Copper',frames=[red]),
                   dict(kind='mesh',task=1,title='Path escape',frames=['../../file']),
                   dict(kind='art',task=0,title='Different bytes',frames=['0'*64])]
            (path/'media.json').write_text(json.dumps(clips))
            p=film.director(dict(self.doc,length='short'))
            film.choose_media(p,path)
            self.assertEqual(p['mediaShots'],1)
            i=next(i for i,b in enumerate(p['beats']) if b['kind']=='footage')
            self.assertEqual(p['beats'][i]['task'],1)
            self.assertEqual(p['beats'][i]['media']['title'],'Copper')
            p["_folder"]=str(path)
            self.assertEqual(film.frame(p,i,2,4,[]).size,(1280,720))
    def test_sparse_and_dense_sources(self):
        self.assertEqual(film.director(dict(title='Idea',tasks=[],length='medium'))['done'],0)
        tasks=[dict(title=f'Update item {i}',status='planned') for i in range(210)]
        p=film.director(dict(title='Backlog',tasks=tasks,length='long'))
        self.assertEqual(len(p['index']),210)
        self.assertEqual(p['chapters'][-1]['task'],209)
        self.assertEqual(len(p['beats']),85)
if __name__=='__main__':unittest.main()
